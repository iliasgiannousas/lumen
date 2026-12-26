use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{Document, FileSearchGroup, FileTree, SearchHit, SplitAxis, TabInfo};
use lumen_ui::editor_view::{
    EditorView, FocusTarget, compute_highlight_rect_px_in_pane, compute_underline_rect_px_in_pane,
};
use lumen_ui::project_search_ui::{
    ProjectSearchAction, ProjectSearchLayout, ProjectSearchPanelState, SidebarMode,
    SidebarModeSwitcherLayout,
};
use lumen_ui::sidebar::SidebarLayout;
use lumen_ui::tabs::TabBarLayout;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_ui_m7_ch_{prefix}_{}_{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn assert_rect_valid(rect: [f32; 4], name: &str) {
    for (i, v) in rect.iter().enumerate() {
        assert!(v.is_finite(), "{name}[{i}] is not finite: {v}");
    }
    assert!(rect[2] >= 0.0, "{name} width negative: {}", rect[2]);
    assert!(rect[3] >= 0.0, "{name} height negative: {}", rect[3]);
}

fn assert_bounds_valid(bounds: [i32; 4], name: &str) {
    assert!(
        bounds[0] <= bounds[2],
        "{name} horizontal TextBounds inverted: left={} > right={}",
        bounds[0],
        bounds[2]
    );
    assert!(
        bounds[1] <= bounds[3],
        "{name} vertical TextBounds inverted: top={} > bottom={}",
        bounds[1],
        bounds[3]
    );
}

#[test]
fn extreme_window_sizes_and_dpi_3x_in_vertical_and_horizontal_splits_with_sidebar() {
    let dir = TempDirGuard::new("extreme_splits");
    fs::write(dir.path.join("a.rs"), "fn a() {}\n").unwrap();
    fs::write(dir.path.join("b.rs"), "fn b() {}\n").unwrap();
    let tree = FileTree::new(&dir.path);

    let mut search_state = ProjectSearchPanelState::new(false, false);
    search_state.set_query("fn");
    let gen_id = search_state.begin_search();
    search_state.apply_progress(
        gen_id,
        vec![FileSearchGroup {
            path: dir.path.join("a.rs"),
            relative_path: "a.rs".to_string(),
            matches: vec![SearchHit {
                line: 0,
                col_start: 0,
                col_end: 2,
                byte_line_preview: "fn a() {}".to_string(),
                preview_match_range: 0..2,
            }],
        }],
        true,
        false,
        None,
    );

    let tabs = vec![
        TabInfo {
            index: 0,
            tab_id: 1,
            file_name: "a.rs".to_string(),
            is_dirty: false,
            is_active: true,
        },
        TabInfo {
            index: 1,
            tab_id: 2,
            file_name: "very_long_second_tab_name_for_narrow_split_pane.rs".to_string(),
            is_dirty: true,
            is_active: false,
        },
    ];

    for &(w, h) in &[(0, 0), (1, 1), (100, 80), (320, 200), (1280, 720)] {
        for &scale in &[1.0, 2.0, 3.0] {
            for &axis in &[SplitAxis::Vertical, SplitAxis::Horizontal] {
                for &ratio in &[
                    0.0,
                    0.2,
                    0.5,
                    0.8,
                    1.0,
                    f32::NAN,
                    f32::INFINITY,
                    -f32::INFINITY,
                ] {
                    for &active_pane in &[0usize, 1] {
                        let mut view = EditorView::new(w, h, scale);
                        view.set_sidebar(true, 240.0);
                        let m =
                            view.metrics_for_panes(Some((axis, ratio, active_pane)), [50, 12000]);

                        assert_rect_valid(m.sidebar_rect_px, "sidebar_rect_px");
                        assert_rect_valid(m.sidebar_border_rect_px, "sidebar_border_rect_px");
                        assert_rect_valid(
                            m.sidebar_top_filler_rect_px,
                            "sidebar_top_filler_rect_px",
                        );
                        assert_rect_valid(m.status_bar_rect_px, "status_bar_rect_px");
                        assert!(m.editor_bottom_y_px >= m.editor_top_y_px);

                        for (idx, p) in m.panes.iter().enumerate() {
                            assert_rect_valid(p.pane_rect_px, &format!("pane[{idx}].pane_rect_px"));
                            assert_rect_valid(p.tab_bar, &format!("pane[{idx}].tab_bar"));
                            assert_rect_valid(
                                p.tab_bar_border,
                                &format!("pane[{idx}].tab_bar_border"),
                            );
                            assert_rect_valid(p.gutter, &format!("pane[{idx}].gutter"));
                            assert_rect_valid(
                                p.gutter_border,
                                &format!("pane[{idx}].gutter_border"),
                            );
                            assert_rect_valid(p.editor, &format!("pane[{idx}].editor"));
                            assert_rect_valid(p.status_hint, &format!("pane[{idx}].status_hint"));
                            assert!(p.editor_bottom_y_px >= p.editor_top_y_px);

                            let tab_layout =
                                TabBarLayout::compute_in_rect(&tabs, p.tab_bar, m.scale_factor);
                            assert_rect_valid(tab_layout.bar_rect_px, "tab_layout.bar_rect_px");
                            for item in &tab_layout.items {
                                assert_rect_valid(item.rect_px, "tab_item.rect_px");
                                assert_bounds_valid(item.bounds_px, "tab_item.bounds_px");
                            }

                            // Verify highlight, underline, and caret clipping never overflow pane bounds.
                            if let Some(hl) =
                                compute_highlight_rect_px_in_pane(&view, p, 0.0, 0, 0.0, 9999.0)
                            {
                                assert_rect_valid(hl, "hl");
                                assert!(hl[0] >= p.text_origin_x_px - 0.01);
                                assert!(hl[0] + hl[2] <= p.editor[0] + p.editor[2] + 0.01);
                                assert!(hl[1] >= p.editor_top_y_px - 0.01);
                                assert!(hl[1] + hl[3] <= p.editor_bottom_y_px + 0.01);
                            }
                            if let Some(ul) =
                                compute_underline_rect_px_in_pane(&view, p, 0.0, 0, 0.0, 9999.0)
                            {
                                assert_rect_valid(ul, "ul");
                                assert!(ul[0] + ul[2] <= p.editor[0] + p.editor[2] + 0.01);
                                assert!(ul[1] + ul[3] <= p.editor_bottom_y_px + 0.01);
                            }
                            if let Some(caret) = view.caret_rect_px_in_pane(0.0, p, 0, 0.0, 2.0) {
                                assert_rect_valid(caret, "caret");
                                assert!(caret[0] + caret[2] <= p.editor[0] + p.editor[2] + 0.01);
                                assert!(caret[1] + caret[3] <= p.editor_bottom_y_px + 0.01);
                            }
                        }

                        if let Some(div) = m.split_divider {
                            assert_rect_valid(div.line_rect_px, "div.line");
                            assert_rect_valid(div.hit_rect_px, "div.hit");
                        }

                        if let Some(sw) =
                            SidebarModeSwitcherLayout::compute(&m, SidebarMode::Search)
                        {
                            assert_rect_valid(sw.bar_rect_px, "sw.bar");
                            assert_bounds_valid(sw.bounds_px, "sw.bounds");
                            let top_y = sw.content_top_y_px();

                            if let Some(sb) = SidebarLayout::compute_below_y(&tree, &m, None, top_y)
                            {
                                assert_rect_valid(sb.panel_rect_px, "sb.panel");
                                assert_bounds_valid(sb.bounds_px, "sb.bounds");
                                for row in &sb.rows {
                                    assert_rect_valid(row.rect_px, "sb.row");
                                }
                            }

                            if let Some(ps) = ProjectSearchLayout::compute_below_y(
                                &search_state,
                                &m,
                                top_y,
                                FocusTarget::ProjectSearchInput,
                            ) {
                                assert_rect_valid(ps.panel_rect_px, "ps.panel");
                                assert_rect_valid(ps.input_rect_px, "ps.input");
                                assert_rect_valid(ps.case_toggle_rect_px, "ps.case");
                                assert_rect_valid(ps.regex_toggle_rect_px, "ps.regex");
                                assert_rect_valid(ps.status_rect_px, "ps.status");
                                assert_bounds_valid(ps.input_bounds_px, "ps.input_bounds");
                                assert_bounds_valid(ps.case_toggle_bounds_px, "ps.case_bounds");
                                assert_bounds_valid(ps.regex_toggle_bounds_px, "ps.regex_bounds");
                                assert_bounds_valid(ps.status_bounds_px, "ps.status_bounds");
                                assert_bounds_valid(ps.results_bounds_px, "ps.results_bounds");
                                for row in &ps.rows {
                                    assert_rect_valid(row.rect_px, "ps.row.rect");
                                    assert_bounds_valid(row.bounds_px, "ps.row.bounds");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn project_search_open_hit_multibyte_char_coords_and_layout_hit_testing() {
    let dir = TempDirGuard::new("multibyte_hit");
    let file = dir.path.join("uni.rs");
    let text = "fn header() {}\nlet emoji = \"🦀日本語_TARGET_αβγ\";\n";
    fs::write(&file, text).unwrap();

    let report = lumen_core::run_project_search(
        &dir.path,
        &lumen_core::SearchOptions {
            query: "TARGET".to_string(),
            ..Default::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(report.total_matches, 1);

    let mut panel = ProjectSearchPanelState::new(false, false);
    panel.set_query("TARGET");
    let g = panel.begin_search();
    assert!(panel.apply_progress(g, report.groups, true, false, None));

    // Row 0 is FileHeader, Row 1 is Hit.
    // Activating the FileHeader toggles collapse/expand (UX-011).
    assert_eq!(panel.activate_row(0), ProjectSearchAction::Redraw);
    assert_eq!(panel.rows().len(), 1);
    assert_eq!(panel.activate_row(0), ProjectSearchAction::Redraw);
    assert_eq!(panel.rows().len(), 2);
    let action = panel.activate_row(1);
    let ProjectSearchAction::OpenHit {
        path,
        line,
        col_start,
        col_end,
    } = action
    else {
        panic!("expected OpenHit, got {action:?}");
    };

    // Simulate App::jump_to_project_hit on Document and confirm char (not byte) coordinates match exact "TARGET".
    let mut doc = Document::open_file(&path).unwrap();
    doc.set_cursor_line_col(line, col_start);
    let clamped_line = line.min(doc.len_lines().saturating_sub(1));
    let line_start = doc.rope().line_to_char(clamped_line);
    let line_len = doc.line_len_chars(clamped_line);
    doc.set_cursor_char(line_start + col_end.min(line_len), true);
    assert_eq!(doc.selected_text().as_deref(), Some("TARGET"));

    // Scroll clamping at max_visible_rows = 0 never panics or underflows.
    assert!(!panel.scroll_by(5, 0));
    assert_eq!(panel.scroll_offset(), 0);
    assert_eq!(panel.move_up(0), ProjectSearchAction::Redraw);
    assert_eq!(panel.move_up(0), ProjectSearchAction::None);

    // Non-finite hit-test coords return None / false cleanly.
    let mut view = EditorView::new(1280, 720, 2.0);
    view.set_sidebar(true, 240.0);
    let m = view.metrics_for_panes(Some((SplitAxis::Vertical, 0.5, 0)), [10, 10]);
    assert!(!m.contains_split_divider(f32::NAN, 100.0));
    assert_eq!(m.pane_at(f32::INFINITY, 100.0), None);
    assert!(!m.pane_editor_contains(0, 500.0, f32::NEG_INFINITY));
    assert_eq!(m.split_ratio_from_cursor(f32::NAN, 100.0), None);
    assert_eq!(m.split_ratio_from_cursor(600.0, f32::INFINITY), None);
}
