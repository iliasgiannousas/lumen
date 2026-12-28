use std::path::PathBuf;

use lumen_core::folding::{FoldState, compute_tree_sitter_folds};
use lumen_core::project_search::{
    ProjectReplaceFilePlan, ProjectReplacePlan, ProjectReplacePreviewLine, ReplaceDiffLineKind,
};
use lumen_core::{Document, FileEncoding, Language, WhitespaceRenderMode};
use lumen_ui::editing_overlay::{
    OverlayViewportParams, compute_bracket_match_highlights, compute_fold_indicators,
    compute_fold_inline_pills, compute_indent_guides, compute_whitespace_glyphs,
    hit_test_fold_gutter,
};
use lumen_ui::editor_view::{EditorView, FocusTarget, MONO_CELL_WIDTH_LOGICAL};
use lumen_ui::project_search_ui::{
    ProjectReplacePreviewRow, ProjectSearchAction, ProjectSearchHitTargetV2,
    ProjectSearchInputField, ProjectSearchLayout, ProjectSearchPanelState, SidebarMode,
    SidebarModeSwitcherLayout, SidebarModeSwitcherLayoutV2,
};
use lumen_ui::search_overlay::{
    SearchOverlayAction, SearchOverlayField, SearchOverlayHitTarget, SearchOverlayState,
};

fn assert_rect_valid(rect: [f32; 4], name: &str) {
    assert!(
        rect.iter().all(|v| v.is_finite()),
        "{name} has non-finite values: {rect:?}"
    );
    assert!(rect[2] >= 0.0, "{name} negative width: {rect:?}");
    assert!(rect[3] >= 0.0, "{name} negative height: {rect:?}");
}

fn assert_bounds_valid(bounds: [i32; 4], name: &str) {
    assert!(
        bounds[0] <= bounds[2] && bounds[1] <= bounds[3],
        "{name} inverted bounds: {bounds:?}"
    );
}

#[test]
fn search_overlay_toggles_regex_error_badge_replace_mode_and_hit_testing() {
    let mut doc = Document::from_text("foo Foo foobar item_1 item_2");
    let mut overlay = SearchOverlayState::new();
    overlay.open_replace(&doc);
    assert!(overlay.is_open());
    assert!(overlay.is_replace_mode());
    assert_eq!(overlay.focused_field(), SearchOverlayField::Find);

    overlay.handle_text("foo", &doc);
    assert_eq!(overlay.matches().len(), 3);

    // Case sensitive toggle (Aa) -> matches "foo" and "foobar" (2 matches).
    overlay.toggle_case_sensitive(&doc);
    assert!(overlay.case_sensitive());
    assert_eq!(overlay.matches().len(), 2);

    // Whole word toggle (\b) -> matches only "foo" (1 match).
    overlay.toggle_whole_word(&doc);
    assert!(overlay.whole_word());
    assert_eq!(overlay.matches().len(), 1);

    // Tab moves focus to Replace field and edits replace_query.
    assert_eq!(overlay.handle_tab(), SearchOverlayAction::Redraw);
    assert_eq!(overlay.focused_field(), SearchOverlayField::Replace);
    assert_eq!(
        overlay.handle_text("bar", &doc),
        SearchOverlayAction::Redraw
    );
    assert_eq!(overlay.replace_query(), "bar");

    // Replace current updates document atomically.
    overlay.replace_current(&mut doc);
    assert_eq!(doc.text(), "bar Foo foobar item_1 item_2");
    assert!(doc.undo());
    assert_eq!(doc.text(), "foo Foo foobar item_1 item_2");

    // Regex toggle (.*) + error badge.
    overlay.handle_tab(); // back to Find
    overlay.toggle_whole_word(&doc); // off
    overlay.toggle_regex(&doc);
    assert!(overlay.use_regex());
    overlay.handle_text("[", &doc); // "foo[" invalid regex
    assert!(overlay.regex_error().is_some());

    let view = EditorView::new(1280, 720, 1.5);
    let metrics = view.metrics(10);
    let layout = overlay.layout(&metrics).unwrap();
    assert!(layout.replace_mode);
    assert_rect_valid(layout.case_toggle_rect_px, "case_toggle");
    assert_rect_valid(layout.regex_toggle_rect_px, "regex_toggle");
    assert_rect_valid(layout.word_toggle_rect_px, "word_toggle");
    assert!(layout.error_badge_rect_px.is_some());
    assert!(layout.replace_input_rect_px.is_some());
    assert!(layout.replace_btn_rect_px.is_some());
    assert!(layout.replace_all_btn_rect_px.is_some());

    assert!(layout.input_bounds_px[2] <= layout.case_toggle_bounds_px[0]);
    assert!(layout.case_toggle_bounds_px[2] <= layout.regex_toggle_bounds_px[0]);
    assert!(layout.regex_toggle_bounds_px[2] <= layout.word_toggle_bounds_px[0]);
    assert!(layout.word_toggle_bounds_px[2] <= layout.counter_bounds_px[0]);

    assert_eq!(
        layout.hit_test(
            layout.case_toggle_rect_px[0] + 2.0,
            layout.case_toggle_rect_px[1] + 2.0
        ),
        Some(SearchOverlayHitTarget::CaseSensitiveToggle)
    );
    assert_eq!(
        layout.hit_test(
            layout.regex_toggle_rect_px[0] + 2.0,
            layout.regex_toggle_rect_px[1] + 2.0
        ),
        Some(SearchOverlayHitTarget::RegexToggle)
    );
    assert_eq!(
        layout.hit_test(
            layout.word_toggle_rect_px[0] + 2.0,
            layout.word_toggle_rect_px[1] + 2.0
        ),
        Some(SearchOverlayHitTarget::WholeWordToggle)
    );
    let r_btn = layout.replace_btn_rect_px.unwrap();
    assert_eq!(
        layout.hit_test(r_btn[0] + 2.0, r_btn[1] + 2.0),
        Some(SearchOverlayHitTarget::ReplaceButton)
    );
    let all_btn = layout.replace_all_btn_rect_px.unwrap();
    assert_eq!(
        layout.hit_test(all_btn[0] + 2.0, all_btn[1] + 2.0),
        Some(SearchOverlayHitTarget::ReplaceAllButton)
    );
}

#[test]
fn sidebar_mode_switcher_v2_fits_five_tabs_without_overlap_or_clipping_at_192_and_240() {
    for width in [192.0_f32, 240.0, 320.0] {
        for scale in [1.0_f64, 1.5, 2.0] {
            let mut view = EditorView::new(1280, 720, scale);
            view.set_sidebar(true, width);
            let metrics = view.metrics(10);

            // Legacy 3-tab switcher still works untouched.
            let legacy = SidebarModeSwitcherLayout::compute(&metrics, SidebarMode::Files).unwrap();
            assert_bounds_valid(legacy.bounds_px, "legacy.bounds");

            let sw = SidebarModeSwitcherLayoutV2::compute(&metrics, SidebarMode::Outline).unwrap();
            assert_rect_valid(sw.bar_rect_px, "v2.bar");
            assert_bounds_valid(sw.bounds_px, "v2.bounds");
            assert_eq!(sw.tab_labels, ["Files", "Find", "Git", "Sym", "Proj"]);

            let cell_w = MONO_CELL_WIDTH_LOGICAL * scale as f32;
            for i in 0..5 {
                assert_rect_valid(sw.tab_rects_px[i], "v2.tab_rect");
                assert_bounds_valid(sw.tab_bounds_px[i], "v2.tab_bounds");
                assert!(
                    sw.tab_bounds_px[i][0] >= sw.bounds_px[0],
                    "tab {i} left out of bar at w={width} scale={scale}"
                );
                assert!(
                    sw.tab_bounds_px[i][2] <= sw.bounds_px[2],
                    "tab {i} right out of bar at w={width} scale={scale}"
                );
                let label_w = sw.tab_labels[i].len() as f32 * cell_w;
                assert!(
                    sw.tab_text_origins_px[i][0] >= sw.tab_rects_px[i][0],
                    "tab {i} text starts before rect at w={width} scale={scale}"
                );
                assert!(
                    sw.tab_text_origins_px[i][0] + label_w
                        <= sw.tab_rects_px[i][0] + sw.tab_rects_px[i][2] + 0.5,
                    "tab {i} ('{}') text clips past tab rect ({} + {} > {} + {}) at w={width} scale={scale}",
                    sw.tab_labels[i],
                    sw.tab_text_origins_px[i][0],
                    label_w,
                    sw.tab_rects_px[i][0],
                    sw.tab_rects_px[i][2]
                );
                if i + 1 < 5 {
                    assert!(
                        sw.tab_bounds_px[i][2] <= sw.tab_bounds_px[i + 1][0],
                        "tab {i} overlaps tab {} at w={width} scale={scale}",
                        i + 1
                    );
                }

                // Hit-test middle of each tab returns its SidebarMode.
                let cx = sw.tab_rects_px[i][0] + sw.tab_rects_px[i][2] * 0.5;
                let cy = sw.tab_rects_px[i][1] + sw.tab_rects_px[i][3] * 0.5;
                assert_eq!(sw.hit_test(cx, cy), Some(sw.tab_modes[i]));
            }
        }
    }
}

#[test]
fn project_search_ui_replace_preview_whole_word_and_hit_test_v2() {
    let mut state = ProjectSearchPanelState::new(false, false);
    state.set_query("foo");
    assert_eq!(
        state.toggle_whole_word(),
        ProjectSearchAction::TriggerSearch
    );
    assert!(state.whole_word());

    assert_eq!(
        state.toggle_replace_mode(),
        ProjectSearchAction::TriggerReplacePreview
    );
    assert!(state.is_replace_mode());
    assert!(state.toggle_focused_input());
    assert_eq!(state.focused_input(), ProjectSearchInputField::Replace);
    assert_eq!(
        state.handle_text("bar"),
        ProjectSearchAction::TriggerReplacePreview
    );
    assert_eq!(state.replace_query(), "bar");

    let file_path = PathBuf::from("/ws/src/lib.rs");
    let plan = ProjectReplacePlan {
        files: vec![ProjectReplaceFilePlan {
            path: file_path.clone(),
            relative_path: "src/lib.rs".to_string(),
            match_count: 1,
            encoding: FileEncoding::Utf8,
            original_text: "let foo = 1;\n".to_string(),
            replaced_text: "let bar = 1;\n".to_string(),
            preview_lines: vec![
                ProjectReplacePreviewLine {
                    kind: ReplaceDiffLineKind::Delete,
                    old_line: Some(0),
                    new_line: None,
                    text: "let foo = 1;".to_string(),
                },
                ProjectReplacePreviewLine {
                    kind: ReplaceDiffLineKind::Insert,
                    old_line: None,
                    new_line: Some(0),
                    text: "let bar = 1;".to_string(),
                },
            ],
        }],
        total_replacements: 1,
    };
    state.set_replace_plan(plan);
    assert_eq!(state.preview_rows().len(), 3);
    assert!(matches!(
        state.preview_rows()[0],
        ProjectReplacePreviewRow::FileHeader {
            collapsed: false,
            ..
        }
    ));

    // Collapsing preview header hides diff lines.
    assert!(state.toggle_preview_file_collapsed(0));
    assert_eq!(state.preview_rows().len(), 1);
    assert!(state.toggle_preview_file_collapsed(0));
    assert_eq!(state.preview_rows().len(), 3);

    assert_eq!(
        state.trigger_replace_all(),
        ProjectSearchAction::ApplyReplaceAll
    );
    assert_eq!(
        state.trigger_replace_file(file_path.clone()),
        ProjectSearchAction::ApplyReplaceFile(file_path.clone())
    );

    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_sidebar(true, 240.0);
    let metrics = view.metrics(10);
    let layout =
        ProjectSearchLayout::compute(&state, &metrics, FocusTarget::ProjectSearchInput).unwrap();
    assert!(layout.replace_mode);
    assert!(layout.whole_word_active);
    assert!(layout.replace_input_focused);
    assert_rect_valid(layout.whole_word_toggle_rect_px, "ps.whole_word");
    let rep_in = layout.replace_input_border_rect_px.unwrap();
    assert_eq!(
        layout.hit_test_v2(rep_in[0] + 4.0, rep_in[1] + 4.0),
        Some(ProjectSearchHitTargetV2::ReplaceInput)
    );
    assert_eq!(
        layout.hit_test_v2(
            layout.whole_word_toggle_border_rect_px[0] + 4.0,
            layout.whole_word_toggle_border_rect_px[1] + 4.0
        ),
        Some(ProjectSearchHitTargetV2::WholeWordToggle)
    );
    let rep_all_btn = layout.replace_all_btn_rect_px.unwrap();
    assert_eq!(
        layout.hit_test_v2(rep_all_btn[0] + 4.0, rep_all_btn[1] + 4.0),
        Some(ProjectSearchHitTargetV2::ReplaceAllButton)
    );
    let file_btn = layout.preview_rows[0].replace_btn_rect_px.unwrap();
    assert_eq!(
        layout.hit_test_v2(file_btn[0] + 2.0, file_btn[1] + 2.0),
        Some(ProjectSearchHitTargetV2::ReplaceFileButton(file_path))
    );
}

#[test]
fn editing_overlay_indent_guides_whitespace_fold_indicators_and_brackets() {
    let src = "fn f() {\n    let a = 1;\n\n    let b = (2);\n}";
    let mut doc = Document::from_text_with_language(src, Language::Rust);
    let view = EditorView::new(1000, 600, 1.0);
    let metrics = view.metrics(doc.len_lines());
    let pane = &metrics.panes[0];
    let params = OverlayViewportParams::default();

    // Cursor inside "(2)" on line 3.
    doc.set_cursor_line_col(3, 12);
    let brackets = compute_bracket_match_highlights(&doc, None, pane, &params);
    assert_eq!(brackets.len(), 2);
    assert_eq!(brackets[0].doc_line, 3);
    assert_eq!(brackets[1].doc_line, 3);
    assert_rect_valid(brackets[0].rect_px, "bracket0");

    // Indent guides: lines 1, 2 (blank between 4-space lines!), and 3 have level 1 guide.
    let guides = compute_indent_guides(&doc, None, None, 0..doc.len_lines(), pane, &params);
    assert!(
        guides
            .iter()
            .any(|g| g.doc_line == 1 && g.level == 1 && g.is_active)
    );
    assert!(guides.iter().any(|g| g.doc_line == 2 && g.level == 1));
    assert!(guides.iter().any(|g| g.doc_line == 3 && g.level == 1));

    // Whitespace glyphs: All vs Selection.
    let all_ws = compute_whitespace_glyphs(
        &doc,
        WhitespaceRenderMode::All,
        None,
        0..doc.len_lines(),
        pane,
        &params,
    );
    assert!(!all_ws.is_empty());
    doc.set_cursor_line_col(1, 0);
    doc.set_cursor_line_col(1, 2); // empty selection -> Selection mode yields 0
    assert!(
        compute_whitespace_glyphs(
            &doc,
            WhitespaceRenderMode::Selection,
            None,
            0..doc.len_lines(),
            pane,
            &params,
        )
        .is_empty()
    );
    doc.set_cursor_char(doc.rope().line_to_char(1), false);
    doc.set_cursor_char(doc.rope().line_to_char(1) + 4, true);
    let sel_ws = compute_whitespace_glyphs(
        &doc,
        WhitespaceRenderMode::Selection,
        None,
        0..doc.len_lines(),
        pane,
        &params,
    );
    assert_eq!(sel_ws.len(), 4);

    // Fold indicators & inline pill.
    let mut fold_state = FoldState::new();
    fold_state.set_ranges(compute_tree_sitter_folds(&doc));
    assert!(fold_state.toggle_fold_at(0));
    let vmap = fold_state.visual_line_map(doc.len_lines());
    let inds = compute_fold_indicators(
        &fold_state,
        &vmap,
        0..vmap.visual_line_count(),
        pane,
        &params,
    );
    assert_eq!(inds.len(), 1);
    assert!(inds[0].is_collapsed);
    assert_eq!(inds[0].label, "[>]");
    assert_eq!(
        hit_test_fold_gutter(&inds, inds[0].rect_px[0] + 2.0, inds[0].rect_px[1] + 2.0),
        Some(0)
    );
    let pills = compute_fold_inline_pills(
        &doc,
        &fold_state,
        &vmap,
        0..vmap.visual_line_count(),
        pane,
        &params,
    );
    assert_eq!(pills.len(), 1);
    assert_eq!(pills[0].hidden_lines, 4);
}

#[test]
fn project_replace_diff_preview_scrolls_and_accounts_for_replace_input_height() {
    let mut view = EditorView::new(1280, 420, 1.0);
    view.set_sidebar(true, 260.0);
    let metrics = view.metrics(10);
    let content_top = ProjectSearchLayout::default_content_top_y_px(&metrics);

    let vis_search = ProjectSearchLayout::max_visible_rows_below_y(&metrics, content_top);
    let vis_replace =
        ProjectSearchLayout::max_visible_rows_below_y_with_replace(&metrics, content_top, true);
    assert!(
        vis_replace < vis_search,
        "replace mode must reserve height for replace input ({vis_replace} vs {vis_search})"
    );

    let mut state = ProjectSearchPanelState::new(false, false);
    state.set_query("foo");
    state.toggle_replace_mode();
    assert_eq!(
        ProjectSearchLayout::max_visible_rows_for_state(&state, &metrics, content_top),
        vis_replace
    );

    // Build more preview rows than fit in the sidebar viewport (and keep state.rows() empty
    // to verify preview scrolling does not depend on search result rows).
    let file_count = vis_replace + 6;
    let mut files = Vec::with_capacity(file_count);
    for i in 0..file_count {
        files.push(ProjectReplaceFilePlan {
            path: PathBuf::from(format!("/ws/src/f{i}.rs")),
            relative_path: format!("src/f{i}.rs"),
            match_count: 1,
            encoding: FileEncoding::Utf8,
            original_text: "let foo = 1;\n".to_string(),
            replaced_text: "let bar = 1;\n".to_string(),
            preview_lines: vec![
                ProjectReplacePreviewLine {
                    kind: ReplaceDiffLineKind::Delete,
                    old_line: Some(0),
                    new_line: None,
                    text: "let foo = 1;".to_string(),
                },
                ProjectReplacePreviewLine {
                    kind: ReplaceDiffLineKind::Insert,
                    old_line: None,
                    new_line: Some(0),
                    text: "let bar = 1;".to_string(),
                },
            ],
        });
    }
    let total_preview_rows = file_count * 3;
    state.set_replace_plan(ProjectReplacePlan {
        files,
        total_replacements: file_count,
    });
    assert_eq!(state.preview_rows().len(), total_preview_rows);
    assert!(state.rows().is_empty());

    let layout0 =
        ProjectSearchLayout::compute(&state, &metrics, FocusTarget::ProjectSearchResults).unwrap();
    assert_eq!(layout0.max_visible_rows, vis_replace);
    assert_eq!(layout0.scroll_offset, 0);
    assert_eq!(layout0.preview_rows.len(), vis_replace);
    assert_eq!(layout0.preview_rows[0].index, 0);

    // Scroll down by 4 rows.
    assert!(state.scroll_by(4, vis_replace));
    assert_eq!(state.scroll_offset(), 4);
    let layout4 =
        ProjectSearchLayout::compute(&state, &metrics, FocusTarget::ProjectSearchResults).unwrap();
    assert_eq!(layout4.scroll_offset, 4);
    assert_eq!(layout4.preview_rows.len(), vis_replace);
    assert_eq!(layout4.preview_rows[0].index, 4);
    assert_eq!(
        layout4.preview_rows.last().unwrap().index,
        4 + vis_replace - 1
    );
    // Hit-test on first visible preview row returns its scrolled index (4).
    let row0 = &layout4.preview_rows[0];
    assert_eq!(
        layout4.hit_test_v2(row0.rect_px[0] + 4.0, row0.rect_px[1] + 4.0),
        Some(ProjectSearchHitTargetV2::PreviewRow(4))
    );

    // Scroll past end clamps cleanly to max_scroll.
    assert!(state.scroll_by(9999, vis_replace));
    let expected_max_scroll = total_preview_rows - vis_replace;
    assert_eq!(state.scroll_offset(), expected_max_scroll);
    let layout_end =
        ProjectSearchLayout::compute(&state, &metrics, FocusTarget::ProjectSearchResults).unwrap();
    assert_eq!(layout_end.scroll_offset, expected_max_scroll);
    assert_eq!(
        layout_end.preview_rows.last().unwrap().index,
        total_preview_rows - 1
    );
}
