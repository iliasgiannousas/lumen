use std::path::{Path, PathBuf};

use lumen_core::semantic_tokens::{InlayHintItem, InlayHintKind};
use lumen_core::symbols_fallback::{StickyScrollHeader, enclosing_symbols_at};
use lumen_core::{Document, OutlineSymbol, SyntaxHighlighter, TabInfo, TabMeta};
use lumen_ui::breadcrumbs::{BREADCRUMBS_HEIGHT_LOGICAL, BreadcrumbSegmentKind, BreadcrumbsLayout};
use lumen_ui::editor_view::{
    EditorView, FocusTarget, TOP_PAD_LOGICAL, ZEN_MAX_WIDTH_LOGICAL, build_visible_rich_spans_ex,
    compute_column_ruler_rects, compute_column_ruler_x_positions,
    doc_col_to_visual_col_with_inlays_for_line, inlay_hint_char_col,
    inlay_hint_extra_cols_before_for_line, pane_with_top_insets,
    visual_col_to_doc_col_with_inlays_for_line,
};
use lumen_ui::file_icons::{IconColorRole, file_icon_for_path};
use lumen_ui::outline_panel::{OutlineHitTarget, OutlinePanelLayout, OutlinePanelState};
use lumen_ui::sticky_scroll::StickyScrollLayout;
use lumen_ui::tabs::{TabBarLayout, TabDragState};

#[test]
fn file_icons_cover_common_languages_special_files_dirs_and_fallback() {
    let dir = file_icon_for_path(Path::new("/ws/src"), true);
    assert_eq!(dir.tag, "DIR");
    assert_eq!(dir.color_role, IconColorRole::Accent);

    assert_eq!(file_icon_for_path(Path::new("main.rs"), false).tag, "RS");
    assert_eq!(file_icon_for_path(Path::new("MAIN.RS"), false).tag, "RS");
    assert_eq!(file_icon_for_path(Path::new("app.ts"), false).tag, "TS");
    assert_eq!(file_icon_for_path(Path::new("app.tsx"), false).tag, "TSX");
    assert_eq!(file_icon_for_path(Path::new("index.js"), false).tag, "JS");
    assert_eq!(file_icon_for_path(Path::new("App.jsx"), false).tag, "JSX");
    assert_eq!(file_icon_for_path(Path::new("script.py"), false).tag, "PY");
    assert_eq!(file_icon_for_path(Path::new("srv.go"), false).tag, "GO");
    assert_eq!(file_icon_for_path(Path::new("lib.c"), false).tag, "C");
    assert_eq!(file_icon_for_path(Path::new("lib.h"), false).tag, "H");
    assert_eq!(file_icon_for_path(Path::new("vec.cpp"), false).tag, "CPP");
    assert_eq!(
        file_icon_for_path(Path::new("Cargo.toml"), false).tag,
        "TML"
    );
    assert_eq!(file_icon_for_path(Path::new("data.json"), false).tag, "JSN");
    assert_eq!(file_icon_for_path(Path::new("ci.yaml"), false).tag, "YML");
    assert_eq!(file_icon_for_path(Path::new("README.md"), false).tag, "MD");
    assert_eq!(file_icon_for_path(Path::new("run.sh"), false).tag, "SH");
    assert_eq!(
        file_icon_for_path(Path::new("index.html"), false).tag,
        "HTM"
    );
    assert_eq!(
        file_icon_for_path(Path::new("styles.css"), false).tag,
        "CSS"
    );
    assert_eq!(
        file_icon_for_path(Path::new("schema.sql"), false).tag,
        "SQL"
    );
    assert_eq!(
        file_icon_for_path(Path::new("Cargo.lock"), false).tag,
        "LCK"
    );
    assert_eq!(
        file_icon_for_path(Path::new(".gitignore"), false).tag,
        "GIT"
    );
    assert_eq!(
        file_icon_for_path(Path::new("unknown.xyz"), false).tag,
        "FILE"
    );
}

#[test]
fn breadcrumbs_layout_formats_relative_path_symbols_hit_tests_and_narrow_elision() {
    let syms = vec![
        OutlineSymbol {
            name: "Engine".to_string(),
            kind_tag: "st".to_string(),
            kind_group: "type".to_string(),
            line: 2,
            utf16_col: 0,
            end_line: 30,
            end_utf16_col: 1,
            depth: 0,
            ..Default::default()
        },
        OutlineSymbol {
            name: "tick".to_string(),
            container_name: "Engine".to_string(),
            kind_tag: "fn".to_string(),
            kind_group: "function".to_string(),
            line: 10,
            utf16_col: 4,
            end_line: 20,
            end_utf16_col: 5,
            depth: 1,
        },
    ];
    let chain = enclosing_symbols_at(&syms, 14, 8);
    let root = Path::new("/ws");
    let file = Path::new("/ws/crates/core/src/engine.rs");

    let layout = BreadcrumbsLayout::compute(
        [0.0, 28.0, 1000.0, BREADCRUMBS_HEIGHT_LOGICAL],
        Some(file),
        Some(root),
        &chain,
        1.0,
    )
    .expect("breadcrumbs layout");
    assert_eq!(
        layout.formatted_text,
        "crates > core > src > engine.rs > Engine > tick"
    );
    assert_eq!(layout.segments.len(), 6);
    assert_eq!(layout.separators.len(), 5);
    assert_eq!(layout.segments[3].kind, BreadcrumbSegmentKind::File);
    assert_eq!(layout.segments[5].kind, BreadcrumbSegmentKind::Symbol);
    assert_eq!(layout.segments[5].line, Some(10));

    let seg_r = layout.segments[5].rect_px;
    assert_eq!(
        layout.hit_test(seg_r[0] + seg_r[2] * 0.5, seg_r[1] + 2.0),
        Some(5)
    );

    // Narrow viewport elides leading directories while staying within 320px.
    let narrow = BreadcrumbsLayout::compute(
        [0.0, 28.0, 320.0, BREADCRUMBS_HEIGHT_LOGICAL],
        Some(file),
        Some(root),
        &chain,
        1.0,
    )
    .expect("narrow breadcrumbs");
    assert!(
        narrow
            .segments
            .iter()
            .any(|s| s.kind == BreadcrumbSegmentKind::File)
    );
    for seg in &narrow.segments {
        assert!(seg.rect_px[0] + seg.rect_px[2] <= 320.0 + 0.5);
    }

    assert!(
        BreadcrumbsLayout::compute([0.0, 0.0, 0.0, 22.0], Some(file), Some(root), &chain, 1.0)
            .is_none()
    );
}

#[test]
fn sticky_scroll_layout_renders_and_hit_tests_at_1x_and_hidpi() {
    let view = EditorView::new(1280, 720, 2.0);
    let metrics = view.metrics(100);
    let headers = vec![
        StickyScrollHeader {
            line: 2,
            end_line: 40,
            depth: 0,
            name: "mod outer".to_string(),
            kind_tag: "ns".to_string(),
            kind_group: "namespace".to_string(),
            display_text: "mod outer {".to_string(),
        },
        StickyScrollHeader {
            line: 8,
            end_line: 25,
            depth: 1,
            name: "run".to_string(),
            kind_tag: "fn".to_string(),
            kind_group: "function".to_string(),
            display_text: "    pub fn run() {".to_string(),
        },
    ];

    let layout = StickyScrollLayout::compute_for_pane(
        &metrics.panes[0],
        &headers,
        view.line_height_logical(),
        view.scale_factor_f32(),
    )
    .expect("sticky scroll layout");
    assert_eq!(layout.rows.len(), 2);
    assert_eq!(layout.rows[0].line, 2);
    assert_eq!(layout.rows[0].line_number_text, "3");
    assert_eq!(layout.rows[1].line, 8);
    assert_eq!(layout.height_px(), 2.0 * view.line_height_logical() * 2.0);

    let r1 = layout.rows[1].rect_px;
    assert_eq!(layout.hit_test(r1[0] + 10.0, r1[1] + 5.0), Some(8));
    assert_eq!(layout.hit_test(r1[0] + 10.0, r1[1] + r1[3] + 10.0), None);
}

#[test]
fn outline_panel_collapse_filter_selection_and_hit_testing() {
    let symbols = vec![
        OutlineSymbol {
            name: "Server".to_string(),
            kind_tag: "st".to_string(),
            kind_group: "type".to_string(),
            line: 1,
            depth: 0,
            ..Default::default()
        },
        OutlineSymbol {
            name: "start".to_string(),
            container_name: "Server".to_string(),
            kind_tag: "mt".to_string(),
            kind_group: "method".to_string(),
            line: 5,
            depth: 1,
            ..Default::default()
        },
        OutlineSymbol {
            name: "stop".to_string(),
            container_name: "Server".to_string(),
            kind_tag: "mt".to_string(),
            kind_group: "method".to_string(),
            line: 12,
            depth: 1,
            ..Default::default()
        },
        OutlineSymbol {
            name: "main".to_string(),
            kind_tag: "fn".to_string(),
            kind_group: "function".to_string(),
            line: 20,
            depth: 0,
            ..Default::default()
        },
    ];

    let mut state = OutlinePanelState::new();
    assert_eq!(state.visible_rows(&symbols).len(), 4);

    // Collapse `Server` -> hides `start` and `stop`.
    assert!(state.toggle_collapse(&symbols[0]));
    let collapsed_rows = state.visible_rows(&symbols);
    assert_eq!(collapsed_rows.len(), 2);
    assert_eq!(collapsed_rows[0].name, "Server");
    assert!(collapsed_rows[0].is_collapsed);
    assert_eq!(collapsed_rows[1].name, "main");

    // Filter ignores collapse and finds matching leaf `stop`.
    state.set_filter_query("stp");
    let filtered = state.visible_rows(&symbols);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].name, "stop");

    state.clear_filter();
    state.expand_all();
    assert_eq!(state.visible_rows(&symbols).len(), 4);

    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_sidebar(true, 240.0);
    let metrics = view.metrics(50);
    let layout = OutlinePanelLayout::compute_below_y(
        &symbols,
        &state,
        &metrics,
        metrics.editor_top_y_px + 24.0,
        true,
    )
    .expect("outline panel layout");
    assert_eq!(layout.rows.len(), 4);

    let filter_r = layout.filter_rect_px;
    assert_eq!(
        layout.hit_test(filter_r[0] + 5.0, filter_r[1] + 5.0),
        Some(OutlineHitTarget::FilterInput)
    );
    let toggle_r = layout.rows[0].toggle_rect_px.unwrap();
    assert_eq!(
        layout.hit_test(toggle_r[0] + 2.0, toggle_r[1] + 2.0),
        Some(OutlineHitTarget::ToggleCollapse(0))
    );
    let row3_r = layout.rows[3].rect_px;
    assert_eq!(
        layout.hit_test(row3_r[0] + 40.0, row3_r[1] + 4.0),
        Some(OutlineHitTarget::SelectRow(3))
    );
}

#[test]
fn tab_bar_meta_pins_preview_icons_close_buttons_and_drag_reorder() {
    let tabs = vec![
        TabMeta {
            info: TabInfo {
                index: 0,
                tab_id: 1,
                file_name: "lib.rs".to_string(),
                is_dirty: false,
                is_active: false,
            },
            path: Some(PathBuf::from("/ws/src/lib.rs")),
            is_pinned: true,
            is_preview: false,
        },
        TabMeta {
            info: TabInfo {
                index: 1,
                tab_id: 2,
                file_name: "main.rs".to_string(),
                is_dirty: true,
                is_active: true,
            },
            path: Some(PathBuf::from("/ws/src/main.rs")),
            is_pinned: false,
            is_preview: false,
        },
        TabMeta {
            info: TabInfo {
                index: 2,
                tab_id: 3,
                file_name: "preview.ts".to_string(),
                is_dirty: false,
                is_active: false,
            },
            path: Some(PathBuf::from("/ws/src/preview.ts")),
            is_pinned: false,
            is_preview: true,
        },
    ];

    let layout = TabBarLayout::compute_meta_in_rect(&tabs, [0.0, 0.0, 1000.0, 28.0], 1.0, true);
    assert_eq!(layout.items.len(), 3);

    // Pinned tab has pin badge, icon, and NO close button.
    assert!(layout.items[0].is_pinned);
    assert!(layout.items[0].pin_rect_px.is_some());
    assert!(layout.items[0].close_rect_px.is_none());
    assert_eq!(layout.items[0].icon.unwrap().tag, "RS");

    // Unpinned tabs have close buttons; preview tab has is_preview flag & TS icon.
    assert!(layout.items[1].close_rect_px.is_some());
    assert!(layout.items[2].is_preview);
    assert_eq!(layout.items[2].icon.unwrap().tag, "TS");

    let pin_r = layout.items[0].pin_rect_px.unwrap();
    assert_eq!(layout.hit_test_pin(pin_r[0] + 2.0, pin_r[1] + 2.0), Some(0));
    let close_r = layout.items[1].close_rect_px.unwrap();
    assert_eq!(
        layout.hit_test_close(close_r[0] + 2.0, close_r[1] + 2.0),
        Some(1)
    );

    // Dragging unpinned tab 1 toward pinned tab 0 clamps drop_index to >= pinned_count (1).
    let drag_unpinned_left = TabDragState {
        source_index: 1,
        tab_id: 2,
        is_pinned: false,
        current_x_px: layout.items[0].rect_px[0] + 5.0,
        current_y_px: 10.0,
        grab_offset_x_px: 20.0,
        tab_width_px: layout.items[1].rect_px[2],
    };
    let vis_left = layout
        .compute_drag_visual(&drag_unpinned_left, 1)
        .expect("drag visual");
    assert_eq!(vis_left.drop_index, 1);

    // Dragging unpinned tab 1 past tab 2 right edge yields drop_index == 2.
    let drag_unpinned_right = TabDragState {
        source_index: 1,
        tab_id: 2,
        is_pinned: false,
        current_x_px: layout.items[2].rect_px[0] + layout.items[2].rect_px[2] - 2.0,
        current_y_px: 10.0,
        grab_offset_x_px: 20.0,
        tab_width_px: layout.items[1].rect_px[2],
    };
    let vis_right = layout
        .compute_drag_visual(&drag_unpinned_right, 1)
        .expect("drag visual");
    assert_eq!(vis_right.drop_index, 2);
}

#[test]
fn editor_view_zen_mode_rulers_top_insets_and_focus_targets() {
    let mut view = EditorView::new(1920, 1080, 1.0);
    view.set_sidebar(true, 260.0);
    view.set_terminal(true, 220.0);
    assert!(!view.zen_mode());

    assert!(view.toggle_zen_mode(200));
    assert!(view.zen_mode());
    let zen_m = view.metrics(200);
    assert!(!zen_m.sidebar_visible);
    assert!(!zen_m.show_status_bar);
    assert!(!zen_m.terminal_visible);
    assert_eq!(zen_m.tab_bar_h_px, 0.0);
    assert_eq!(zen_m.panes[0].pane_rect_px[2], ZEN_MAX_WIDTH_LOGICAL);
    assert!(zen_m.panes[0].pane_rect_px[0] > 0.0);
    assert_eq!(zen_m.panes[0].editor_bottom_y_px, 1080.0);

    // Narrow viewport under Zen mode fits within 320px without overflowing.
    let mut narrow_zen = EditorView::new(320, 200, 1.0);
    narrow_zen.set_zen_mode(true, 50);
    let narrow_m = narrow_zen.metrics(50);
    assert_eq!(narrow_m.panes[0].pane_rect_px[0], 0.0);
    assert_eq!(narrow_m.panes[0].pane_rect_px[2], 320.0);

    // Column rulers (80, 100, 120) and horizontal scroll clipping.
    view.set_zen_mode(false, 200);
    let m = view.metrics(200);
    let cell_w = view.mono_cell_width_logical();
    let xs = compute_column_ruler_x_positions(&m.panes[0], &[80, 100, 120], 0.0, cell_w, 1.0);
    assert_eq!(xs.len(), 3);
    assert!(xs[0].1 < xs[1].1 && xs[1].1 < xs[2].1);
    let rects = compute_column_ruler_rects(&m.panes[0], &[0, 80, 120], 0.0, cell_w, 1.0);
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[0].1[2], 1.0);

    // Breadcrumbs & sticky-scroll top insets shrink content_pane cleanly.
    let insets = pane_with_top_insets(m.panes[0], 22.0, 40.0);
    assert_eq!(insets.breadcrumbs_rect_px.unwrap()[3], 22.0);
    assert_eq!(
        insets.sticky_scroll_rect_px.unwrap()[1],
        m.panes[0].editor_top_y_px + 22.0
    );
    assert_eq!(insets.sticky_scroll_rect_px.unwrap()[3], 40.0);
    assert_eq!(
        insets.content_pane.editor_top_y_px,
        m.panes[0].editor_top_y_px + 62.0
    );
    assert_eq!(
        insets.content_pane.editor[1],
        m.panes[0].editor_top_y_px + 62.0
    );

    // Preserve all M0 FocusTarget variants.
    let targets = [
        FocusTarget::Editor,
        FocusTarget::SidebarFiles,
        FocusTarget::SidebarProjects,
        FocusTarget::SidebarOutline,
        FocusTarget::SidebarSourceControl,
        FocusTarget::ProblemsPanel,
        FocusTarget::Settings,
        FocusTarget::DiffView,
        FocusTarget::PeekWidget,
        FocusTarget::HierarchyPopup,
    ];
    assert_eq!(targets.len(), 10);
}

#[test]
fn inlay_hint_non_bmp_utf16_parity_across_spans_caret_and_hit_testing() {
    // Line 0: "let 🦀 = 1;"
    //   chars: l(0) e(1) t(2) ' '(3) 🦀(4, 2 UTF-16 units) ' '(5, utf16=6) '='(6, utf16=7) ...
    // Line 1: "call(🦀, x);"
    //   chars: c(0) a(1) l(2) l(3) '('(4) 🦀(5, 2 UTF-16 units) ','(6, utf16=7) ' '(7, utf16=8) 'x'(8, utf16=9)
    let doc = Document::from_text("let 🦀 = 1;\ncall(🦀, x);\n");
    let line0 = doc.line_str(0).unwrap();
    let line1 = doc.line_str(1).unwrap();

    let hints = vec![
        InlayHintItem {
            line: 0,
            col_utf16: 6, // right after '🦀' (char col 5)
            label: ": i32".to_string(),
            kind: InlayHintKind::Type,
            padding_left: false,
            padding_right: true,
        },
        InlayHintItem {
            line: 1,
            col_utf16: 9, // before 'x' (char col 8)
            label: "b".to_string(),
            kind: InlayHintKind::Parameter,
            padding_left: false,
            padding_right: true,
        },
    ];

    assert_eq!(inlay_hint_char_col(Some(&line0), 6), 5);
    assert_eq!(inlay_hint_char_col(None, 6), 6);
    assert_eq!(inlay_hint_char_col(Some(&line1), 9), 8);

    // build_visible_rich_spans_ex places hints at char col 5 (line 0) and char col 8 (line 1).
    let mut hl = SyntaxHighlighter::new();
    let (_gutter, body, _spans, rendered_hints) =
        build_visible_rich_spans_ex(&doc, &[0, 1], &mut hl, &[], &hints, 256);
    assert_eq!(rendered_hints.len(), 2);
    assert_eq!(rendered_hints[0].visual_col_start, 5);
    assert_eq!(rendered_hints[0].visual_col_end, 11); // ": i32 " = 6 chars
    assert_eq!(rendered_hints[1].visual_col_start, 8);
    assert_eq!(rendered_hints[1].visual_col_end, 11); // "b: " = 3 chars
    assert!(body.contains("let 🦀: i32  = 1;"));
    assert!(body.contains("call(🦀, b: x);"));

    // For Type hint at char col 5: doc_col 5 does not shift, doc_col 6 ('=') shifts by 6.
    assert_eq!(
        inlay_hint_extra_cols_before_for_line(&hints, 0, Some(&line0), 5),
        0
    );
    assert_eq!(
        inlay_hint_extra_cols_before_for_line(&hints, 0, Some(&line0), 6),
        6
    );
    assert_eq!(
        doc_col_to_visual_col_with_inlays_for_line(&hints, 0, Some(&line0), 5),
        5
    );
    assert_eq!(
        doc_col_to_visual_col_with_inlays_for_line(&hints, 0, Some(&line0), 6),
        12
    );
    assert_eq!(
        visual_col_to_doc_col_with_inlays_for_line(&hints, 0, Some(&line0), 8),
        5
    );
    assert_eq!(
        visual_col_to_doc_col_with_inlays_for_line(&hints, 0, Some(&line0), 12),
        6
    );

    // Caret rect and pixel hit-testing agree across both lines.
    let view = EditorView::new(1280, 720, 1.0);
    let metrics = view.metrics(doc.len_lines());
    let pane = &metrics.panes[0];
    let cell_w = view.mono_cell_width_logical();

    let caret_at_col5 = view
        .caret_rect_px_in_pane_scrolled_for_line(
            0.0,
            0.0,
            pane,
            0,
            5,
            5.0 * cell_w,
            2.0,
            None,
            &hints,
            Some(&line0),
        )
        .unwrap();
    assert!((caret_at_col5[0] - (pane.text_origin_x_px + 5.0 * cell_w)).abs() < 1e-2);

    let caret_at_col6 = view
        .caret_rect_px_in_pane_scrolled_for_line(
            0.0,
            0.0,
            pane,
            0,
            6,
            6.0 * cell_w,
            2.0,
            None,
            &hints,
            Some(&line0),
        )
        .unwrap();
    assert!((caret_at_col6[0] - (pane.text_origin_x_px + 12.0 * cell_w)).abs() < 1e-2);

    let line0_y = (pane.editor_top_y_px + TOP_PAD_LOGICAL + 4.0) as f64;
    assert_eq!(
        view.pixel_to_line_col_in_pane_ex(
            pane,
            0.0,
            0.0,
            &doc,
            caret_at_col6[0] as f64,
            line0_y,
            None,
            &hints,
        ),
        (0, 6)
    );
    // Clicking inside the rendered Type hint (visual col 8) snaps to doc col 5 (char col after 🦀).
    assert_eq!(
        view.pixel_to_line_col_in_pane_ex(
            pane,
            0.0,
            0.0,
            &doc,
            (pane.text_origin_x_px + 8.0 * cell_w) as f64,
            line0_y,
            None,
            &hints,
        ),
        (0, 5)
    );

    // Parameter hint on line 1 shifts doc_col 8 ('x') to visual col 11.
    let caret_line1_col8 = view
        .caret_rect_px_in_pane_scrolled_for_line(
            0.0,
            0.0,
            pane,
            1,
            8,
            8.0 * cell_w,
            2.0,
            None,
            &hints,
            Some(&line1),
        )
        .unwrap();
    assert!((caret_line1_col8[0] - (pane.text_origin_x_px + 11.0 * cell_w)).abs() < 1e-2);

    let line1_y =
        (pane.editor_top_y_px + TOP_PAD_LOGICAL + view.line_height_logical() + 4.0) as f64;
    assert_eq!(
        view.pixel_to_line_col_in_pane_ex(
            pane,
            0.0,
            0.0,
            &doc,
            caret_line1_col8[0] as f64,
            line1_y,
            None,
            &hints,
        ),
        (1, 8)
    );
    assert_eq!(
        view.pixel_to_line_col_in_pane_ex(
            pane,
            0.0,
            0.0,
            &doc,
            (pane.text_origin_x_px + 12.0 * cell_w) as f64,
            line1_y,
            None,
            &hints,
        ),
        (1, 9)
    );
}

#[test]
fn breadcrumbs_layout_directory_paths_without_workspace_root_accumulate_cleanly() {
    // Deep absolute path without workspace_root keeps last 3 segments with accurate directory paths.
    let deep_file = Path::new("/home/user/repo/crates/ui/src/breadcrumbs.rs");
    let deep = BreadcrumbsLayout::compute(
        [0.0, 0.0, 1000.0, BREADCRUMBS_HEIGHT_LOGICAL],
        Some(deep_file),
        None,
        &[],
        1.0,
    )
    .expect("deep breadcrumbs");
    assert_eq!(deep.formatted_text, "ui > src > breadcrumbs.rs");
    assert_eq!(deep.segments.len(), 3);
    assert_eq!(deep.segments[0].kind, BreadcrumbSegmentKind::Directory);
    assert_eq!(
        deep.segments[0].path.as_deref(),
        Some(Path::new("/home/user/repo/crates/ui"))
    );
    assert_eq!(deep.segments[1].kind, BreadcrumbSegmentKind::Directory);
    assert_eq!(
        deep.segments[1].path.as_deref(),
        Some(Path::new("/home/user/repo/crates/ui/src"))
    );
    assert_eq!(deep.segments[2].kind, BreadcrumbSegmentKind::File);
    assert_eq!(deep.segments[2].path.as_deref(), Some(deep_file));

    // Shallow absolute path without workspace_root.
    let shallow_file = Path::new("/src/main.rs");
    let shallow = BreadcrumbsLayout::compute(
        [0.0, 0.0, 1000.0, BREADCRUMBS_HEIGHT_LOGICAL],
        Some(shallow_file),
        None,
        &[],
        1.0,
    )
    .expect("shallow breadcrumbs");
    assert_eq!(shallow.formatted_text, "src > main.rs");
    assert_eq!(shallow.segments[0].path.as_deref(), Some(Path::new("/src")));
    assert_eq!(shallow.segments[1].path.as_deref(), Some(shallow_file));

    // Relative path without workspace_root.
    let rel_file = Path::new("crates/ui/main.rs");
    let rel = BreadcrumbsLayout::compute(
        [0.0, 0.0, 1000.0, BREADCRUMBS_HEIGHT_LOGICAL],
        Some(rel_file),
        None,
        &[],
        1.0,
    )
    .expect("relative breadcrumbs");
    assert_eq!(rel.formatted_text, "crates > ui > main.rs");
    assert_eq!(rel.segments[0].path.as_deref(), Some(Path::new("crates")));
    assert_eq!(
        rel.segments[1].path.as_deref(),
        Some(Path::new("crates/ui"))
    );
    assert_eq!(rel.segments[2].path.as_deref(), Some(rel_file));

    // Absolute path outside workspace_root preserves root prefix cleanly.
    let outside_file = Path::new("/tmp/foo/bar.rs");
    let outside = BreadcrumbsLayout::compute(
        [0.0, 0.0, 1000.0, BREADCRUMBS_HEIGHT_LOGICAL],
        Some(outside_file),
        Some(Path::new("/other")),
        &[],
        1.0,
    )
    .expect("outside breadcrumbs");
    assert_eq!(outside.formatted_text, "tmp > foo > bar.rs");
    assert_eq!(outside.segments[0].path.as_deref(), Some(Path::new("/tmp")));
    assert_eq!(
        outside.segments[1].path.as_deref(),
        Some(Path::new("/tmp/foo"))
    );
    assert_eq!(outside.segments[2].path.as_deref(), Some(outside_file));
}
