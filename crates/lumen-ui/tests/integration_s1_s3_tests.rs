use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::bookmarks::BookmarkStore;
use lumen_core::editing::CaseTransform;
use lumen_core::encoding::{
    FileEncoding, LineEnding, decode_bytes, encode_string, ensure_final_newline,
    trim_trailing_whitespace,
};
use lumen_core::folding::{FoldState, compute_tree_sitter_folds};
use lumen_core::pane::PaneTabState;
use lumen_core::project_search::{
    ProjectSearchOptions, apply_project_replace, build_replace_preview,
};
use lumen_core::semantic_tokens::{InlayHintItem, InlayHintKind, SemanticTokenSpan};
use lumen_core::snippets::{SnippetLibrary, SnippetSession};
use lumen_core::symbols_fallback::{
    enclosing_symbols_at, extract_tree_sitter_outline, sticky_scroll_headers_with_doc,
};
use lumen_core::{
    BufferId, BufferManager, DiagnosticItem, DiagnosticSeverity, DiagnosticStore, Document,
    HighlightKind, Language, LumenConfig, PaneState, SearchOptions, Selection, SyntaxHighlighter,
    WhitespaceRenderMode, WorkspaceIndex, builtin_commands, default_config_toml,
};
use lumen_lsp::{
    HierarchyItemInfo, LocationTarget, ParameterInfo, SignatureHelpInfo, SignatureInfo,
    WorkspaceSymbolItem,
};
use lumen_ui::breadcrumbs::BreadcrumbsLayout;
use lumen_ui::editing_overlay::{
    OverlayViewportParams, compute_bracket_match_highlights, compute_fold_indicators,
    compute_fold_inline_pills, compute_indent_guides, compute_whitespace_glyphs,
};
use lumen_ui::editor_view::{
    EditorView, FocusTarget, LineSpanKind, build_visible_rich_spans_ex, compute_column_ruler_rects,
    inlay_hint_display_text, pane_with_top_insets, visible_doc_lines_for_visual_range,
};
use lumen_ui::file_icons::file_icon_for_path;
use lumen_ui::hierarchy_popup::{
    HierarchyAction, HierarchyDirection, HierarchyKind, HierarchyPopupState,
};
use lumen_ui::outline_panel::{OutlinePanelLayout, OutlinePanelState};
use lumen_ui::palette::{PaletteAction, PaletteMode, PaletteState};
use lumen_ui::peek_widget::{PeekAction, PeekMode, PeekTargetItem, PeekWidgetState};
use lumen_ui::problems_panel::{
    BottomPanelTab, ProblemsAction, ProblemsPanelLayout, ProblemsPanelState,
};
use lumen_ui::project_search_ui::{
    ProjectSearchLayout, ProjectSearchPanelState, SidebarMode, SidebarModeSwitcherLayoutV2,
};
use lumen_ui::search_overlay::SearchOverlayState;
use lumen_ui::signature_help::SignatureHelpState;
use lumen_ui::sticky_scroll::StickyScrollLayout;
use lumen_ui::tabs::TabBarLayout;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_int_s1_s3_{prefix}_{}_{id}",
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

#[test]
fn s1_search_replace_folding_encoding_snippets_and_overlays_integrate() {
    let dir = TempDirGuard::new("s1");
    let src_path = dir.path.join("lib.rs");
    let initial = "use std::fmt;\nuse std::io;\n\nfn greet(name: &str) {\n    let foo_bar = 1;\n    let foo = 2;\n    println!(\"{name}\");\n}\n";
    fs::write(&src_path, initial).unwrap();

    // In-file search toggles (Aa, .*, \b) and regex capture replace with single atomic undo.
    let mut doc = Document::open_file(&src_path).unwrap();
    let mut search = SearchOverlayState::new();
    search.open_replace(&doc);
    search.toggle_case_sensitive(&doc);
    search.toggle_whole_word(&doc);
    assert!(search.options().whole_word);
    let _ = search.handle_text("foo", &doc);
    // Whole-word matches `foo`, not `foo_bar`.
    assert_eq!(search.matches().len(), 1);
    search.toggle_whole_word(&doc);
    assert_eq!(search.matches().len(), 2);

    let mut regex_search = SearchOverlayState::new();
    regex_search.open_replace(&doc);
    regex_search.toggle_regex(&doc);
    let _ = regex_search.handle_text(r"let (\w+) =", &doc);
    regex_search.handle_tab();
    regex_search.set_replace_query("const $1 =");
    let replaced = regex_search.replace_all(&mut doc);
    assert_eq!(replaced, 2);
    assert!(doc.text().contains("const foo_bar = 1;"));
    assert!(doc.text().contains("const foo = 2;"));
    assert!(doc.undo());
    assert_eq!(doc.text(), initial);

    // Word nav, comments, line ops, auto-pairs selection wrapping, bracket match.
    doc.set_cursor_line_col(4, 8);
    doc.move_word_right_with_selection(true);
    assert_eq!(doc.selected_text().as_deref(), Some("foo_bar"));
    assert!(doc.transform_case(CaseTransform::Uppercase));
    assert!(doc.text().contains("FOO_BAR"));
    assert!(doc.toggle_line_comment());
    assert!(doc.text().contains("//"));
    assert!(doc.undo());
    assert!(doc.undo());

    doc.set_cursor_line_col(3, 21); // at '{'
    assert!(doc.jump_to_matching_bracket());
    assert_eq!(doc.line_col().0, 7);

    // Auto-pair selection wrap.
    doc.set_selections_clamped(&[Selection::new(0, 3)], 0);
    assert!(doc.insert_auto_pair('"'));
    assert!(doc.text().starts_with("\"use\""));
    assert!(doc.undo());

    // Code folding + VisualLineMap + EditorView + overlay indicators/pills/guides/whitespace.
    let view = EditorView::new(1280, 720, 1.0);
    let metrics = view.metrics(doc.len_lines());
    let pane = &metrics.panes[0];
    let params = OverlayViewportParams {
        tab_size: 4,
        scroll_y_logical: 0.0,
        scroll_x_logical: 0.0,
        line_height_logical: view.line_height_logical(),
        cell_w_logical: view.mono_cell_width_logical(),
        scale_factor: 1.0,
    };
    let guides = compute_indent_guides(&doc, None, None, 0..doc.len_lines(), pane, &params);
    assert!(!guides.is_empty());

    let mut fold_state = FoldState::new();
    fold_state.set_ranges(compute_tree_sitter_folds(&doc));
    assert!(fold_state.toggle_fold_at(3));
    let fold_map = fold_state.visual_line_map(doc.len_lines());
    assert!(fold_map.visual_line_count() < doc.len_lines());

    let vis =
        view.visible_line_range_for_pane_with_folds(0.0, pane, doc.len_lines(), Some(&fold_map));
    let inds = compute_fold_indicators(&fold_state, &fold_map, vis.clone(), pane, &params);
    assert!(!inds.is_empty());
    let pills = compute_fold_inline_pills(&doc, &fold_state, &fold_map, vis.clone(), pane, &params);
    assert!(!pills.is_empty());
    let ws = compute_whitespace_glyphs(
        &doc,
        WhitespaceRenderMode::All,
        Some(&fold_map),
        vis,
        pane,
        &params,
    );
    assert!(!ws.is_empty());
    doc.set_cursor_line_col(3, 21);
    let bms_folded = compute_bracket_match_highlights(&doc, Some(&fold_map), pane, &params);
    assert_eq!(bms_folded.len(), 1);
    let bms_unfolded = compute_bracket_match_highlights(&doc, None, pane, &params);
    assert_eq!(bms_unfolded.len(), 2);

    // Project Search & Replace diff preview + apply + SidebarModeSwitcherLayoutV2 (192px & 240px).
    let mut ps = ProjectSearchPanelState::new(false, false);
    ps.set_replace_mode(true);
    let _ = ps.handle_text("println!");
    let _ = ps.set_replace_query("eprintln!");
    let opts = ProjectSearchOptions {
        base: SearchOptions {
            query: "println!".to_string(),
            case_sensitive: true,
            use_regex: false,
            max_total_matches: 100,
            max_per_file: 50,
        },
        whole_word: true,
    };
    let plan = build_replace_preview(&dir.path, &opts, "eprintln!").unwrap();
    assert_eq!(plan.total_replacements, 1);
    ps.set_replace_plan(plan.clone());
    assert!(!ps.preview_rows().is_empty());
    let report = apply_project_replace(&plan, None).unwrap();
    assert_eq!(report.files_modified, 1);
    assert!(fs::read_to_string(&src_path).unwrap().contains("eprintln!"));

    for width in [192.0f32, 240.0f32] {
        let mut narrow_view = EditorView::new(1280, 720, 1.0);
        narrow_view.set_sidebar(true, width);
        let m = narrow_view.metrics(10);
        let sw = SidebarModeSwitcherLayoutV2::compute(&m, SidebarMode::Search).unwrap();
        assert_eq!(sw.tab_modes.len(), 5);
        for i in 0..4 {
            assert!(
                sw.tab_rects_px[i][0] + sw.tab_rects_px[i][2] <= sw.tab_rects_px[i + 1][0] + 0.5
            );
        }
        let ps_layout = ProjectSearchLayout::compute_below_y(
            &ps,
            &m,
            sw.content_top_y_px(),
            FocusTarget::ProjectSearchInput,
        )
        .unwrap();
        assert!(ps_layout.replace_input_rect_px.is_some());
        assert!(ps_layout.replace_all_btn_rect_px.is_some());
    }

    // Encoding, EOL, trim trailing whitespace, final newline, and snippet tabstops.
    let decoded = decode_bytes(b"a  \r\nb\t ");
    assert_eq!(decoded.encoding, FileEncoding::Utf8);
    assert_eq!(decoded.line_ending, LineEnding::CrLf);
    let ws_trimmed = trim_trailing_whitespace(&decoded.text);
    let mut eol_doc = Document::from_text(&ws_trimmed);
    eol_doc.convert_line_ending(LineEnding::Lf);
    let eol_text = eol_doc.text();
    let trimmed = ensure_final_newline(&eol_text, LineEnding::Lf);
    assert_eq!(trimmed, "a\nb\n");
    let encoded_16 = encode_string(&trimmed, FileEncoding::Utf16Le, LineEnding::Lf);
    assert_eq!(decode_bytes(&encoded_16).text, trimmed);

    let mut lib = SnippetLibrary::default();
    let json = r#"{"fn": {"prefix": "fnm", "scope": "rust", "body": ["fn ${1:name}(${2:arg}) {", "    $0", "}"]}}"#;
    lib.load_from_json_str(json).unwrap();
    let snip = lib.find_by_prefix("fnm", Language::Rust).unwrap().clone();
    let mut sdoc = Document::from_text_with_language("", Language::Rust);
    let mut sess = SnippetSession::start(&mut sdoc, &snip.body_text()).unwrap();
    assert!(sess.is_active());
    sdoc.insert_str("run");
    sess.update_on_edit(3, 7, 3);
    assert!(sess.next_tabstop(&mut sdoc));
    assert!(sess.prev_tabstop(&mut sdoc));
    assert!(sess.next_tabstop(&mut sdoc));
    assert!(sess.next_tabstop(&mut sdoc));
    assert!(!sess.is_active());
}

#[test]
fn s2_lsp_ui_inlay_hints_semantic_tokens_problems_peek_hierarchy_and_workspace_symbols() {
    let dir = TempDirGuard::new("s2");
    let file = dir.path.join("sample.rs");
    let code = "fn add(a: i32, b: i32) -> i32 {\n    let sum = a + b;\n    sum\n}\n";
    fs::write(&file, code).unwrap();
    let doc = Document::open_file(&file).unwrap();

    // Inlay hints + semantic tokens + VisualLineMap integrated in EditorView & rich spans.
    let hints = vec![InlayHintItem {
        line: 1,
        col_utf16: 11,
        label: ": i32".to_string(),
        kind: InlayHintKind::Type,
        padding_left: false,
        padding_right: true,
    }];
    let line1_byte = doc.rope().line_to_byte(1);
    let sem_tokens = vec![SemanticTokenSpan {
        start_byte: line1_byte + 8,
        end_byte: line1_byte + 11,
        kind: HighlightKind::Variable,
    }];
    let mut hl = SyntaxHighlighter::new();
    let doc_lines = visible_doc_lines_for_visual_range(0..4, doc.len_lines(), None);
    let (_g, body, spans, rendered_hints) =
        build_visible_rich_spans_ex(&doc, &doc_lines, &mut hl, &sem_tokens, &hints, 256);
    assert!(body.contains("sum: i32  = a + b;"));
    assert_eq!(rendered_hints.len(), 1);
    assert!(
        spans
            .iter()
            .any(|(_, k)| matches!(k, LineSpanKind::InlayHint(_)))
    );

    let view = EditorView::new(1280, 720, 1.0);
    let metrics = view.metrics(doc.len_lines());
    let pane = &metrics.panes[0];
    let caret_before = view
        .caret_rect_px_in_pane_scrolled_ex(
            0.0,
            0.0,
            pane,
            1,
            14,
            14.0 * view.mono_cell_width_logical(),
            2.0,
            None,
            &[],
        )
        .unwrap();
    let caret_with_inlay = view
        .caret_rect_px_in_pane_scrolled_ex(
            0.0,
            0.0,
            pane,
            1,
            14,
            14.0 * view.mono_cell_width_logical(),
            2.0,
            None,
            &hints,
        )
        .unwrap();
    let hint_len = inlay_hint_display_text(&hints[0]).chars().count() as f32;
    assert!(
        (caret_with_inlay[0] - caret_before[0] - hint_len * view.mono_cell_width_logical()).abs()
            < 1e-2
    );

    // Signature Help popup anchored using inlay-adjusted caret.
    let mut sig_state = SignatureHelpState::new();
    sig_state.open(
        1,
        BufferId(0),
        0,
        (1, 14),
        SignatureHelpInfo {
            signatures: vec![SignatureInfo {
                label: "fn add(a: i32, b: i32) -> i32".to_string(),
                documentation: Some("Adds two numbers".to_string()),
                parameters: vec![
                    ParameterInfo {
                        label: "a: i32".to_string(),
                        documentation: None,
                    },
                    ParameterInfo {
                        label: "b: i32".to_string(),
                        documentation: None,
                    },
                ],
                active_parameter: Some(1),
            }],
            active_signature: Some(0),
            active_parameter: Some(1),
        },
    );
    let sig_layout = sig_state.layout(caret_with_inlay, pane.editor, 1.0);
    assert!(sig_layout.active_param_highlight_rect_px.is_some());

    // Problems panel synced from DiagnosticStore.
    let mut store = DiagnosticStore::new();
    store.replace_for_path(
        &file,
        vec![DiagnosticItem {
            line: 1,
            col_start: 8,
            col_end: 11,
            severity: DiagnosticSeverity::Error,
            message: "test error".to_string(),
        }],
    );
    let mut problems = ProblemsPanelState::new();
    problems.sync_from_store(&store);
    assert_eq!(problems.error_count(), 1);
    let mut term_view = EditorView::new(1280, 720, 1.0);
    term_view.set_terminal(true, 220.0);
    let tm = term_view.metrics(doc.len_lines());
    assert_ne!(BottomPanelTab::Problems, BottomPanelTab::Terminal);
    let pl = problems.layout(tm.terminal_rect_px, 1.0);
    assert_eq!(
        problems.activate_visible_row(0),
        ProblemsAction::JumpToDiagnostic {
            path: lumen_core::normalize_path(&file),
            line: 1,
            col: 8,
        }
    );
    assert!(pl.panel_rect_px[3] > 0.0);
    let _: fn(&ProblemsPanelState, [f32; 4], f32) -> ProblemsPanelLayout =
        ProblemsPanelState::layout;

    // Peek widget & Hierarchy popup & Workspace symbols (# prefix).
    let mut peek = PeekWidgetState::new();
    peek.open(
        PeekMode::References,
        0,
        3,
        vec![
            PeekTargetItem::from_location(
                LocationTarget {
                    path: file.clone(),
                    line: 0,
                    col: 3,
                },
                Some(&dir.path),
                2,
                4,
            ),
            PeekTargetItem::from_location(
                LocationTarget {
                    path: file.clone(),
                    line: 2,
                    col: 4,
                },
                Some(&dir.path),
                2,
                4,
            ),
        ],
    );
    let peek_layout = peek.layout(caret_with_inlay, pane.editor, 1.0);
    assert!(peek_layout.card_rect_px[0] >= pane.editor[0]);
    assert!(matches!(
        peek.move_down(peek_layout.visible_target_rows),
        PeekAction::Redraw
    ));
    assert_eq!(
        peek.handle_enter(),
        PeekAction::JumpToTarget(LocationTarget {
            path: file.clone(),
            line: 2,
            col: 4
        })
    );

    let mut hier = HierarchyPopupState::new();
    let root_item = HierarchyItemInfo {
        name: "add".to_string(),
        kind_tag: "fn",
        detail: None,
        target: LocationTarget {
            path: file.clone(),
            line: 0,
            col: 3,
        },
        selection_line: 0,
        selection_col_utf16: 3,
        children: Vec::new(),
    };
    hier.open_with_roots(
        HierarchyKind::Call,
        HierarchyDirection::IncomingOrSupertypes,
        vec![root_item],
    );
    let hl_layout = hier.layout([0.0, 0.0, 1280.0, 720.0], 1.0);
    assert!(hl_layout.panel_rect_px[2] > 0.0);
    assert!(matches!(
        hier.toggle_direction(),
        HierarchyAction::SwitchDirection { .. }
    ));
    hier.open_with_roots(
        HierarchyKind::Call,
        HierarchyDirection::OutgoingOrSubtypes,
        vec![HierarchyItemInfo {
            name: "helper".to_string(),
            kind_tag: "fn",
            detail: None,
            target: LocationTarget {
                path: file.clone(),
                line: 1,
                col: 4,
            },
            selection_line: 1,
            selection_col_utf16: 4,
            children: Vec::new(),
        }],
    );
    assert_eq!(
        hier.handle_enter(),
        HierarchyAction::JumpTo(LocationTarget {
            path: file.clone(),
            line: 1,
            col: 4
        })
    );

    let mut idx = WorkspaceIndex::new(dir.path.clone());
    let mut pal = PaletteState::new();
    pal.open(PaletteMode::Files, &mut idx);
    let _ = pal.handle_text("#add", &mut idx);
    assert_eq!(pal.mode(), PaletteMode::WorkspaceSymbols);
    pal.set_workspace_symbols(vec![WorkspaceSymbolItem {
        name: "add".to_string(),
        kind_tag: "fn",
        container_name: None,
        target: LocationTarget {
            path: file.clone(),
            line: 0,
            col: 3,
        },
    }]);
    assert_eq!(
        pal.handle_enter(),
        PaletteAction::OpenWorkspaceSymbol {
            path: file,
            line: 0,
            col: 3,
        }
    );
}

#[test]
fn s3_breadcrumbs_sticky_scroll_outline_tabs_bookmarks_rulers_zen_and_no_minimap() {
    let dir = TempDirGuard::new("s3");
    let file_a = dir.path.join("main.rs");
    let file_b = dir.path.join("util.rs");
    let code = "struct Engine {\n    val: i32,\n}\n\nimpl Engine {\n    fn run(&self) {\n        let x = self.val;\n        println!(\"{x}\");\n    }\n}\n";
    fs::write(&file_a, code).unwrap();
    fs::write(&file_b, "pub fn util() {}\n").unwrap();

    let doc = Document::open_file(&file_a).unwrap();
    let symbols = extract_tree_sitter_outline(&doc);
    assert!(!symbols.is_empty());

    // Outline panel + Breadcrumbs + Sticky Scroll + Top Insets.
    let outline = OutlinePanelState::new();
    let rows = outline.visible_rows(&symbols);
    assert!(!rows.is_empty());
    let enclosing = enclosing_symbols_at(&symbols, 6, 8);
    let sticky_headers = sticky_scroll_headers_with_doc(&doc, &symbols, 6, 5);
    assert!(!sticky_headers.is_empty());

    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_sidebar(true, 240.0);
    let m = view.metrics(doc.len_lines());
    let sw = SidebarModeSwitcherLayoutV2::compute(&m, SidebarMode::Outline).unwrap();
    let ol =
        OutlinePanelLayout::compute_below_y(&symbols, &outline, &m, sw.content_top_y_px(), true)
            .unwrap();
    assert!(!ol.rows.is_empty());

    let raw_pane = m.panes[0];
    let tentative = pane_with_top_insets(raw_pane, 24.0, 0.0);
    let ss = StickyScrollLayout::compute_for_pane(
        &tentative.content_pane,
        &sticky_headers,
        view.line_height_logical(),
        1.0,
    )
    .unwrap();
    let insets = pane_with_top_insets(raw_pane, 24.0, ss.height_px());
    let bc = BreadcrumbsLayout::compute(
        insets.breadcrumbs_rect_px.unwrap(),
        Some(&file_a),
        Some(&dir.path),
        &enclosing,
        1.0,
    )
    .unwrap();
    assert!(!bc.segments.is_empty());
    assert!(insets.sticky_scroll_rect_px.is_some());
    assert_eq!(ss.rows.len(), sticky_headers.len());

    // Tabs: Pin, Preview promotion, Reorder, Close Others, Close Right, Reopen Closed Tab, File Icons.
    let mut bm = BufferManager::new();
    let (b1, _) = bm.open_or_focus_with_status(&file_a).unwrap();
    let (b2, _) = bm.open_or_focus_with_status(&file_b).unwrap();
    let mut pane = PaneState::new(1, b1);
    let mut tab_state = PaneTabState::default();
    pane.open_preview_tab(b2, &mut tab_state);
    assert!(tab_state.is_preview(b2));
    assert!(pane.promote_preview_tab(b2, &mut tab_state));
    assert!(!tab_state.is_preview(b2));
    assert_eq!(pane.toggle_pin_tab(1, &mut tab_state), Some(true));
    // Pinned tab moves to index 0!
    assert_eq!(pane.tabs[0], b2);

    let metas = pane.tab_metas_for(&bm, &tab_state);
    let tab_layout = TabBarLayout::compute_meta_in_rect(&metas, raw_pane.tab_bar, 1.0, true);
    assert_eq!(
        tab_layout.items[0].icon,
        Some(file_icon_for_path(&file_b, false))
    );
    assert!(tab_layout.items[0].is_pinned);

    // Bookmarks, Column Rulers, Zen Mode.
    let mut bookmarks = BookmarkStore::new();
    let norm_file_a = lumen_core::normalize_path(&file_a);
    assert!(bookmarks.toggle(&file_a, 6));
    assert!(bookmarks.toggle(&file_a, 2));
    assert_eq!(
        bookmarks.next_bookmark(Some(&file_a), 0),
        Some((norm_file_a.clone(), 2))
    );
    assert_eq!(
        bookmarks.prev_bookmark(Some(&file_a), 3),
        Some((norm_file_a, 2))
    );

    let rulers = compute_column_ruler_rects(
        &insets.content_pane,
        &[80, 100, 120],
        0.0,
        view.mono_cell_width_logical(),
        1.0,
    );
    assert!(!rulers.is_empty());

    view.set_zen_mode(true, doc.len_lines());
    let zm = view.metrics(doc.len_lines());
    assert!(!zm.sidebar_visible);
    assert!(!zm.show_status_bar);
    assert!(!zm.terminal_visible);
    assert!(zm.editor_canvas_rect_px[0] > 0.0);

    // Hard Exclusion Verification: NO Minimap anywhere in commands, config, or source!
    for cmd in builtin_commands() {
        assert!(!cmd.id.as_str().to_ascii_lowercase().contains("minimap"));
        assert!(!cmd.label.to_ascii_lowercase().contains("minimap"));
    }
    let cfg = LumenConfig::default();
    let cfg_toml = default_config_toml();
    assert!(!cfg_toml.to_ascii_lowercase().contains("minimap"));
    let _ = cfg;
    let ui_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in fs::read_dir(&ui_src).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            let content = fs::read_to_string(&p).unwrap();
            for line in content.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                assert!(
                    !trimmed.to_ascii_lowercase().contains("minimap"),
                    "unexpected minimap code in {}: {trimmed}",
                    p.display()
                );
            }
        }
    }
}
