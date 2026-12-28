use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{Document, FileSearchGroup, FileTree, SearchHit, SplitAxis, TabInfo};
use lumen_ui::editor_view::{
    EditorView, FocusTarget, compute_highlight_rect_px_in_pane,
    compute_selection_line_segments_for_range, compute_underline_rect_px_in_pane,
    virtual_text_fits_pane,
};
use lumen_ui::project_search_ui::{
    ProjectSearchAction, ProjectSearchHitTarget, ProjectSearchLayout, ProjectSearchPanelState,
    SearchResultRow, SidebarMode, SidebarModeSwitcherLayout,
};
use lumen_ui::sidebar::{SIDEBAR_HEADER_HEIGHT_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout};
use lumen_ui::tabs::TabBarLayout;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_ui_m7_layout_{prefix}_{}_{id}",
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
        "{name} horizontal TextBounds inverted: {} > {}",
        bounds[0],
        bounds[2]
    );
    assert!(
        bounds[1] <= bounds[3],
        "{name} vertical TextBounds inverted: {} > {}",
        bounds[1],
        bounds[3]
    );
}

#[test]
fn layout_metrics_single_and_split_vertical_horizontal_dpi_and_extremes() {
    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_sidebar(true, 240.0);

    // Single mode preserves full-width tab_bar and no filler/divider.
    let single = view.metrics(100);
    assert_eq!(single.pane_count, 1);
    assert_eq!(single.split_divider, None);
    assert_eq!(single.active_pane_index, 0);
    assert_eq!(single.sidebar_top_filler_rect_px, [0.0; 4]);
    assert_eq!(single.panes[0].tab_bar, [0.0, 0.0, 1280.0, 28.0]);
    assert_eq!(single.tab_bar_rect_px, [0.0, 0.0, 1280.0, 28.0]);
    assert_eq!(single.panes[0].pane_rect_px[0], 241.0);

    // Vertical split with sidebar visible @ 1.5x DPI.
    let mut hidpi = EditorView::new(1920, 1080, 1.5);
    hidpi.set_sidebar(true, 240.0);
    let m_vert = hidpi.metrics_for_panes(Some((SplitAxis::Vertical, 0.5, 1)), [50, 1200]);
    assert_eq!(m_vert.pane_count, 2);
    assert_eq!(m_vert.active_pane_index, 1);
    assert_eq!(
        m_vert.sidebar_top_filler_rect_px,
        [0.0, 0.0, m_vert.sidebar_w_px, m_vert.tab_bar_h_px]
    );
    let p0 = m_vert.panes[0];
    let p1 = m_vert.panes[1];
    let div = m_vert.split_divider.expect("vertical divider");
    assert_eq!(div.axis, SplitAxis::Vertical);
    assert_eq!(p0.pane_rect_px[0], m_vert.sidebar_w_px + 1.0);
    assert_eq!(p0.tab_bar[0], p0.pane_rect_px[0]);
    assert_eq!(p0.tab_bar[2], p0.pane_rect_px[2]);
    assert_eq!(p0.pane_rect_px[0] + p0.pane_rect_px[2], div.line_rect_px[0]);
    assert_eq!(
        div.line_rect_px[0] + div.line_rect_px[2],
        p1.pane_rect_px[0]
    );
    assert_eq!(p1.pane_rect_px[0] + p1.pane_rect_px[2], m_vert.screen_w_px);
    // Different line counts give different gutter widths per pane.
    assert!(p1.gutter_w_px > p0.gutter_w_px);
    // Active pane fields mirror pane 1 while global editor_bottom_y_px remains intact.
    assert_eq!(m_vert.tab_bar_rect_px, p1.tab_bar);
    assert_eq!(m_vert.editor_canvas_rect_px, p1.editor);

    // Hit-test divider, panes, and ratio clamping.
    let div_x = div.line_rect_px[0];
    assert!(m_vert.contains_split_divider(div_x, 200.0));
    assert!(!m_vert.contains_split_divider(p0.editor[0] + 20.0, 200.0));
    assert_eq!(m_vert.pane_at(p0.pane_rect_px[0] + 5.0, 10.0), Some(0));
    assert_eq!(m_vert.pane_at(p1.pane_rect_px[0] + 5.0, 10.0), Some(1));
    assert_eq!(m_vert.pane_at(100.0, 100.0), None); // inside sidebar
    assert!(!m_vert.pane_editor_contains(0, p0.pane_rect_px[0] + 5.0, 5.0)); // tab bar
    assert!(m_vert.pane_editor_contains(0, p0.editor[0] + 5.0, p0.editor_top_y_px + 5.0));
    assert!(!m_vert.pane_editor_contains(0, p1.editor[0] + 5.0, p1.editor_top_y_px + 5.0));

    assert_eq!(m_vert.split_ratio_from_cursor(0.0, 200.0), Some(0.2));
    assert_eq!(m_vert.split_ratio_from_cursor(10_000.0, 200.0), Some(0.8));

    // Horizontal split @ 1.0x DPI.
    let mut horiz_view = EditorView::new(1280, 720, 1.0);
    horiz_view.set_sidebar(true, 200.0);
    let m_horiz = horiz_view.metrics_for_panes(Some((SplitAxis::Horizontal, 0.25, 0)), [10, 10]);
    let hp0 = m_horiz.panes[0];
    let hp1 = m_horiz.panes[1];
    let hdiv = m_horiz.split_divider.expect("horizontal divider");
    assert_eq!(hdiv.axis, SplitAxis::Horizontal);
    assert_eq!(hp0.pane_rect_px[1], 0.0);
    assert_eq!(hp0.editor_bottom_y_px, hdiv.line_rect_px[1]);
    assert_eq!(
        hdiv.line_rect_px[1] + hdiv.line_rect_px[3],
        hp1.pane_rect_px[1]
    );
    assert_eq!(hp1.tab_bar[1], hp1.pane_rect_px[1]);
    assert_eq!(hp1.editor_bottom_y_px, m_horiz.editor_bottom_y_px);
    // Sidebar still spans full editor height regardless of horizontal split.
    assert_eq!(
        m_horiz.sidebar_rect_px,
        [
            0.0,
            m_horiz.editor_top_y_px,
            m_horiz.sidebar_w_px,
            m_horiz.editor_bottom_y_px - m_horiz.editor_top_y_px
        ]
    );
    assert!(m_horiz.contains_split_divider(400.0, hdiv.line_rect_px[1]));
    assert_eq!(m_horiz.split_ratio_from_cursor(400.0, 0.0), Some(0.2));
    assert_eq!(m_horiz.split_ratio_from_cursor(400.0, 5000.0), Some(0.8));

    // Extreme viewports + ratios never produce NaN or negative sizes.
    for &(w, h) in &[(0, 0), (1, 1), (320, 200), (3840, 2160)] {
        for &scale in &[1.0, 1.5, 2.0] {
            for &sidebar in &[false, true] {
                for &axis in &[SplitAxis::Vertical, SplitAxis::Horizontal] {
                    for &ratio in &[0.0, 0.5, 1.0, f32::NAN] {
                        let mut v = EditorView::new(w, h, scale);
                        v.set_sidebar(sidebar, 240.0);
                        let m = v.metrics_for_panes(Some((axis, ratio, 1)), [100, 100]);
                        assert_rect_valid(m.sidebar_top_filler_rect_px, "filler");
                        for (idx, p) in m.panes.iter().enumerate() {
                            assert_rect_valid(p.pane_rect_px, &format!("pane[{idx}]"));
                            assert_rect_valid(p.tab_bar, &format!("pane[{idx}].tab_bar"));
                            assert_rect_valid(p.gutter, &format!("pane[{idx}].gutter"));
                            assert_rect_valid(p.editor, &format!("pane[{idx}].editor"));
                        }
                        if let Some(d) = m.split_divider {
                            assert_rect_valid(d.line_rect_px, "divider.line");
                            assert_rect_valid(d.hit_rect_px, "divider.hit");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn pane_scoped_scroll_clipping_hit_test_and_selection_segments() {
    let view = EditorView::new(1200, 800, 1.5);
    let m = view.metrics_for_panes(Some((SplitAxis::Horizontal, 0.3, 0)), [100, 100]);
    let p0 = &m.panes[0];
    let p1 = &m.panes[1];

    // Shorter top pane has larger max_scroll than taller bottom pane.
    let max0 = view.max_scroll_logical_for_height(view.editor_height_logical_for_pane(p0), 100);
    let max1 = view.max_scroll_logical_for_height(view.editor_height_logical_for_pane(p1), 100);
    assert!(max0 > max1);
    assert_eq!(view.clamp_scroll_for_pane(f32::NAN, p0, 100), 0.0);
    assert_eq!(view.clamp_scroll_for_pane(99_999.0, p1, 100), max1);

    // Wheel scrolling & cursor centering per pane.
    let s1 = view.scroll_wheel_lines_for_pane(0.0, -2.0, p1, 100);
    assert!(s1 > 0.0);
    let s1_px = view.scroll_wheel_pixels_for_pane(s1, 30.0, p1, 100);
    assert!(s1_px < s1);
    let centered = view.center_on_line_in_pane(p1, 50, 100);
    assert!(
        view.visible_line_range_for_pane(centered, p1, 100)
            .contains(&50)
    );
    let ensured = view.ensure_cursor_visible_in_pane(0.0, 80, p0, 100);
    assert!(
        view.visible_line_range_for_pane(ensured, p0, 100)
            .contains(&80)
    );

    // Vertical split clipping: highlights, underlines, carets, and virtual text never bleed into pane 1.
    let vm = view.metrics_for_panes(Some((SplitAxis::Vertical, 0.5, 0)), [20, 20]);
    let vp0 = &vm.panes[0];
    let vp1 = &vm.panes[1];
    let vp0_right = vp0.editor[0] + vp0.editor[2];

    let wide_hl = compute_highlight_rect_px_in_pane(&view, vp0, 0.0, 0, 0.0, 5000.0).unwrap();
    assert!(wide_hl[0] >= vp0.text_origin_x_px);
    assert!(wide_hl[0] + wide_hl[2] <= vp0_right);

    let wide_ul = compute_underline_rect_px_in_pane(&view, vp0, 0.0, 0, 0.0, 5000.0).unwrap();
    assert!(wide_ul[0] >= vp0.text_origin_x_px);
    assert!(wide_ul[0] + wide_ul[2] <= vp0_right);

    // Offscreen caret to the right of pane 0 returns None instead of bleeding into pane 1.
    assert!(
        view.caret_rect_px_in_pane(0.0, vp0, 0, 5000.0, 2.0)
            .is_none()
    );
    let inactive_caret = view.caret_rect_px_in_pane(0.0, vp1, 1, 0.0, 1.0).unwrap();
    let active_caret = view.caret_rect_px_in_pane(0.0, vp1, 1, 0.0, 2.0).unwrap();
    assert!(active_caret[2] > inactive_caret[2]);

    assert!(virtual_text_fits_pane(vp0, 1.5, 20.0, 40.0));
    assert!(!virtual_text_fits_pane(vp0, 1.5, 2000.0, 40.0));

    // Pixel-to-line-col roundtrip in pane 1.
    let doc = Document::from_text("alpha\nbeta gamma\nomega");
    let cell_w = view.mono_cell_width_logical();
    let caret1 = view
        .caret_rect_px_in_pane(0.0, vp1, 1, 5.0 * cell_w, 2.0)
        .unwrap();
    assert_eq!(
        view.pixel_to_line_col_in_pane(
            vp1,
            0.0,
            &doc,
            caret1[0] as f64,
            (caret1[1] + caret1[3] * 0.5) as f64,
        ),
        (1, 5)
    );
    assert_eq!(
        view.pixel_to_char_index_in_pane(
            vp1,
            0.0,
            &doc,
            caret1[0] as f64,
            (caret1[1] + caret1[3] * 0.5) as f64,
        ),
        doc.rope().line_to_char(1) + 5
    );

    // Selection line segments for arbitrary range without mutating Document.
    let segs = compute_selection_line_segments_for_range(&doc, Some((11, 2)), 0..3);
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].line, 0);
    assert_eq!(segs[0].col_start, 2);
    assert!(segs[0].extends_past_eol);
    assert_eq!(segs[1].line, 1);
    assert_eq!(segs[1].col_end, 5);
    assert!(!segs[1].extends_past_eol);
    assert!(compute_selection_line_segments_for_range(&doc, None, 0..3).is_empty());
}

#[test]
fn tab_bar_compute_in_rect_positions_and_hit_tests_per_pane() {
    let view = EditorView::new(1280, 720, 1.5);
    let m = view.metrics_for_panes(Some((SplitAxis::Vertical, 0.5, 1)), [10, 10]);
    let tabs0 = vec![
        TabInfo {
            index: 0,
            tab_id: 1,
            file_name: "lib.rs".to_string(),
            is_dirty: false,
            is_active: true,
        },
        TabInfo {
            index: 1,
            tab_id: 2,
            file_name: "main.rs".to_string(),
            is_dirty: true,
            is_active: false,
        },
    ];
    let tabs1 = vec![TabInfo {
        index: 0,
        tab_id: 3,
        file_name: "pane.rs".to_string(),
        is_dirty: false,
        is_active: true,
    }];

    let l0 = TabBarLayout::compute_in_rect(&tabs0, m.panes[0].tab_bar, m.scale_factor);
    let l1 = TabBarLayout::compute_in_rect(&tabs1, m.panes[1].tab_bar, m.scale_factor);

    assert_eq!(l0.bar_rect_px, m.panes[0].tab_bar);
    assert_eq!(l1.bar_rect_px, m.panes[1].tab_bar);
    for item in l0.items.iter().chain(l1.items.iter()) {
        assert_rect_valid(item.rect_px, "pane_tab.rect_px");
        assert_bounds_valid(item.bounds_px, "pane_tab.bounds_px");
    }
    let second_tab_x = l0.items[1].rect_px[0] + 10.0;
    let tab_y = m.panes[0].tab_bar[1] + 10.0;
    assert_eq!(l0.hit_test(second_tab_x, tab_y), Some(1));
    assert_eq!(l1.hit_test(second_tab_x, tab_y), None);

    let p1_tab_x = l1.items[0].rect_px[0] + 10.0;
    assert_eq!(l1.hit_test(p1_tab_x, tab_y), Some(0));
}

#[test]
fn sidebar_mode_switcher_and_sidebar_below_y_layout() {
    let dir = TempDirGuard::new("switcher");
    fs::write(dir.path.join("a.rs"), "").unwrap();
    fs::write(dir.path.join("b.rs"), "").unwrap();
    let tree = FileTree::new(&dir.path);

    let mut view = EditorView::new(1280, 720, 1.5);
    assert!(SidebarModeSwitcherLayout::compute(&view.metrics(10), SidebarMode::Files).is_none());

    view.set_sidebar(true, 240.0);
    let m = view.metrics(10);
    let sw_files = SidebarModeSwitcherLayout::compute(&m, SidebarMode::Files).unwrap();
    let sw_search = SidebarModeSwitcherLayout::compute(&m, SidebarMode::Search).unwrap();

    assert_eq!(
        sw_files.bar_rect_px[3],
        (SIDEBAR_HEADER_HEIGHT_LOGICAL * 1.5).round()
    );
    assert_eq!(
        sw_files.active_underline_rect_px[0],
        sw_files.files_tab_rect_px[0]
    );
    assert_eq!(
        sw_search.active_underline_rect_px[0],
        sw_search.search_tab_rect_px[0]
    );
    assert_bounds_valid(sw_files.bounds_px, "switcher.bounds");

    assert_eq!(
        sw_files.hit_test(
            sw_files.files_tab_rect_px[0] + 5.0,
            sw_files.files_tab_rect_px[1] + 5.0
        ),
        Some(SidebarMode::Files)
    );
    assert_eq!(
        sw_files.hit_test(
            sw_files.search_tab_rect_px[0] + 5.0,
            sw_files.search_tab_rect_px[1] + 5.0
        ),
        Some(SidebarMode::Search)
    );
    assert_eq!(
        sw_files.hit_test(10.0, sw_files.content_top_y_px() + 1.0),
        None
    );

    let content_top = sw_files.content_top_y_px();
    let sb = SidebarLayout::compute_below_y(&tree, &m, None, content_top).unwrap();
    assert_eq!(sb.rows[0].rect_px[1], content_top);
    assert_eq!(
        SidebarLayout::row_at_y_below(&m, content_top, 0, tree.rows().len(), content_top + 2.0),
        Some(0)
    );
    assert_eq!(
        SidebarLayout::row_at_y_below(
            &m,
            content_top,
            0,
            tree.rows().len(),
            content_top + SIDEBAR_ROW_HEIGHT_LOGICAL * 1.5 + 2.0
        ),
        Some(1)
    );
    assert_eq!(
        SidebarLayout::row_at_y_below(&m, content_top, 0, tree.rows().len(), content_top - 2.0),
        None
    );
    assert!(
        SidebarLayout::max_visible_rows_below_y(&m, content_top)
            <= SidebarLayout::max_visible_rows(&m)
    );
    assert!(
        sb.bounds_px[2] < (m.sidebar_rect_px[0] + m.sidebar_rect_px[2]).round() as i32,
        "sidebar text bounds should leave right padding before the sidebar border"
    );

    for width in [192.0_f32, 240.0, 320.0] {
        for scale in [1.0_f64, 1.5, 2.0] {
            let mut v = EditorView::new(1280, 720, scale);
            v.set_sidebar(true, width);
            let vm = v.metrics(10);
            let sw = SidebarModeSwitcherLayout::compute(&vm, SidebarMode::Files).unwrap();
            assert_bounds_valid(sw.files_bounds_px, "sw.files_bounds");
            assert_bounds_valid(sw.search_bounds_px, "sw.search_bounds");
            assert_bounds_valid(sw.projects_bounds_px, "sw.projects_bounds");
            assert!(sw.files_bounds_px[0] >= sw.bounds_px[0]);
            assert!(sw.projects_bounds_px[2] <= sw.bounds_px[2]);
            assert!(
                sw.files_bounds_px[2] <= sw.search_bounds_px[0],
                "Files tab text bounds must not overlap Search tab text bounds"
            );
            assert!(
                sw.search_bounds_px[2] <= sw.projects_bounds_px[0],
                "Search tab text bounds must not overlap Projects tab text bounds"
            );
        }
    }
}

#[test]
fn project_search_panel_state_generation_progress_navigation_and_layout() {
    let mut state = ProjectSearchPanelState::new(false, false);
    assert_eq!(state.status_label(), "Type to search");
    assert_eq!(
        state.handle_text("foo\n"),
        ProjectSearchAction::TriggerSearch
    );
    assert_eq!(state.query(), "foo");

    let gen1 = state.begin_search();
    assert_eq!(gen1, 1);
    assert!(state.is_searching());
    assert_eq!(state.status_label(), "Searching...");

    let gen2 = state.begin_search();
    assert_eq!(gen2, 2);

    let group = FileSearchGroup {
        path: PathBuf::from("/ws/src/main.rs"),
        relative_path: "src/main.rs".to_string(),
        matches: vec![
            SearchHit {
                line: 4,
                col_start: 8,
                col_end: 11,
                byte_line_preview: "let foo = 1;".to_string(),
                preview_match_range: 4..7,
            },
            SearchHit {
                line: 9,
                col_start: 0,
                col_end: 3,
                byte_line_preview: "foo();".to_string(),
                preview_match_range: 0..3,
            },
        ],
    };

    // Stale generation is ignored.
    assert!(!state.apply_progress(gen1, vec![group.clone()], true, false, None));
    assert!(state.groups().is_empty());

    // Current generation appends results and updates status.
    assert!(state.apply_progress(gen2, vec![group], true, false, None));
    assert!(!state.is_searching());
    assert_eq!(state.total_matches(), 2);
    assert_eq!(state.rows().len(), 3);
    assert!(matches!(
        state.rows()[0],
        SearchResultRow::FileHeader { .. }
    ));
    assert_eq!(state.status_label(), "2 results in 1 file");

    // Navigation & activation (UX-011: FileHeader toggles collapse/expand).
    assert_eq!(state.activate_selected(), ProjectSearchAction::Redraw); // collapses row 0
    assert_eq!(state.rows().len(), 1);
    assert_eq!(state.activate_selected(), ProjectSearchAction::Redraw); // expands row 0
    assert_eq!(state.rows().len(), 3);
    assert_eq!(state.move_down(2), ProjectSearchAction::Redraw);
    assert_eq!(state.selected_row(), 1);
    assert_eq!(
        state.activate_selected(),
        ProjectSearchAction::OpenHit {
            path: PathBuf::from("/ws/src/main.rs"),
            line: 4,
            col_start: 8,
            col_end: 11,
        }
    );
    assert_eq!(state.move_down(2), ProjectSearchAction::Redraw);
    assert_eq!(state.scroll_offset(), 1);
    assert_eq!(state.move_up(2), ProjectSearchAction::Redraw);
    assert_eq!(state.selected_row(), 1);

    // Truncated and error status labels.
    let gen3 = state.begin_search();
    assert!(state.apply_progress(gen3, Vec::new(), true, true, None));
    assert_eq!(state.status_label(), "0+ (capped)");
    let gen4 = state.begin_search();
    assert!(state.apply_progress(
        gen4,
        Vec::new(),
        true,
        false,
        Some("regex error:\n  unclosed `[`".to_string())
    ));
    assert_eq!(state.status_label(), "regex error: unclosed `[`");

    // Toggles, backspace, clear.
    assert_eq!(
        state.toggle_case_sensitive(),
        ProjectSearchAction::TriggerSearch
    );
    assert!(state.case_sensitive());
    assert_eq!(state.toggle_regex(), ProjectSearchAction::TriggerSearch);
    assert!(state.use_regex());
    assert_eq!(state.handle_backspace(), ProjectSearchAction::TriggerSearch);
    assert_eq!(state.query(), "fo");
    assert_eq!(state.clear_query(), ProjectSearchAction::TriggerSearch);
    assert_eq!(state.toggle_case_sensitive(), ProjectSearchAction::Redraw);

    // Layout & hit-testing across DPI scales.
    let gen5 = state.set_query("foo");
    assert_eq!(gen5, ProjectSearchAction::TriggerSearch);
    let g = state.begin_search();
    state.apply_progress(
        g,
        vec![FileSearchGroup {
            path: PathBuf::from("/ws/a.rs"),
            relative_path: "a.rs".to_string(),
            matches: vec![SearchHit {
                line: 0,
                col_start: 0,
                col_end: 3,
                byte_line_preview: "foo".to_string(),
                preview_match_range: 0..3,
            }],
        }],
        true,
        false,
        None,
    );

    for &(w, h) in &[(100, 80), (320, 200), (1280, 720), (3840, 2160)] {
        for &scale in &[1.0, 1.5, 2.0] {
            let mut view = EditorView::new(w, h, scale);
            view.set_sidebar(true, 240.0);
            let m = view.metrics(10);
            if let Some(layout) =
                ProjectSearchLayout::compute(&state, &m, FocusTarget::ProjectSearchInput)
            {
                assert!(layout.input_focused);
                assert_rect_valid(layout.panel_rect_px, "ps.panel");
                assert_rect_valid(layout.input_border_rect_px, "ps.input_border");
                assert_rect_valid(layout.input_rect_px, "ps.input");
                assert_rect_valid(layout.case_toggle_border_rect_px, "ps.case");
                assert_rect_valid(layout.regex_toggle_border_rect_px, "ps.regex");
                assert_rect_valid(layout.status_rect_px, "ps.status");
                assert_bounds_valid(layout.input_bounds_px, "ps.input_bounds");
                assert_bounds_valid(layout.case_toggle_bounds_px, "ps.case_bounds");
                assert_bounds_valid(layout.regex_toggle_bounds_px, "ps.regex_bounds");
                assert_bounds_valid(layout.status_bounds_px, "ps.status_bounds");
                assert_bounds_valid(layout.results_bounds_px, "ps.results_bounds");

                for row in &layout.rows {
                    assert_rect_valid(row.rect_px, "ps.row.rect");
                    assert_bounds_valid(row.bounds_px, "ps.row.bounds");
                }

                if w >= 320 && h >= 200 {
                    assert_eq!(
                        layout.hit_test(
                            layout.input_border_rect_px[0] + 4.0,
                            layout.input_border_rect_px[1] + 4.0
                        ),
                        Some(ProjectSearchHitTarget::Input)
                    );
                    assert_eq!(
                        layout.hit_test(
                            layout.case_toggle_border_rect_px[0] + 4.0,
                            layout.case_toggle_border_rect_px[1] + 4.0
                        ),
                        Some(ProjectSearchHitTarget::CaseSensitiveToggle)
                    );
                    assert_eq!(
                        layout.hit_test(
                            layout.regex_toggle_border_rect_px[0] + 4.0,
                            layout.regex_toggle_border_rect_px[1] + 4.0
                        ),
                        Some(ProjectSearchHitTarget::RegexToggle)
                    );
                    if layout.rows.len() > 1 {
                        assert_eq!(
                            layout.hit_test(
                                layout.rows[1].rect_px[0] + 4.0,
                                layout.rows[1].rect_px[1] + 4.0
                            ),
                            Some(ProjectSearchHitTarget::ResultRow(1))
                        );
                    }
                }
            }
        }
    }
}
