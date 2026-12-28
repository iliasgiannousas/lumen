use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::diagnostics::{DiagnosticSeverityFilter, DiagnosticStore};
use lumen_core::semantic_tokens::{
    SemanticTokenLegend, SemanticTokenSpan, merge_semantic_tokens, merge_semantic_tokens_for_line,
};
use lumen_core::{BufferId, DiagnosticItem, DiagnosticSeverity, HighlightKind, WorkspaceIndex};
use lumen_lsp::{
    HierarchyItemInfo, LocationTarget, ParameterInfo, SignatureHelpInfo, SignatureInfo,
    WorkspaceSymbolItem,
};
use lumen_ui::editor_view::EditorView;
use lumen_ui::hierarchy_popup::{
    HierarchyAction, HierarchyDirection, HierarchyHitTarget, HierarchyKind, HierarchyPopupState,
};
use lumen_ui::palette::{PaletteAction, PaletteMode, PaletteState};
use lumen_ui::peek_widget::{PeekAction, PeekMode, PeekTargetItem, PeekWidgetState};
use lumen_ui::problems_panel::{
    BottomPanelTab, ProblemsAction, ProblemsHitTarget, ProblemsPanelState,
};
use lumen_ui::signature_help::SignatureHelpState;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_ui_s2_{prefix}_{}_{}",
            std::process::id(),
            id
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

fn assert_rect_inside(inner: [f32; 4], outer: [f32; 4], label: &str) {
    assert!(
        inner[0] >= outer[0] - 0.5
            && inner[1] >= outer[1] - 0.5
            && inner[0] + inner[2] <= outer[0] + outer[2] + 0.5
            && inner[1] + inner[3] <= outer[1] + outer[3] + 0.5,
        "{label}: inner {inner:?} escaped outer {outer:?}"
    );
}

#[test]
fn signature_help_state_cycling_active_param_and_layouts() {
    let mut sig = SignatureHelpState::new();
    let info = SignatureHelpInfo {
        signatures: vec![
            SignatureInfo {
                label: "fn foo(alpha: i32, beta: &str) -> bool".to_string(),
                documentation: Some("First overload doc".to_string()),
                parameters: vec![
                    ParameterInfo {
                        label: "alpha: i32".to_string(),
                        documentation: Some("first param".to_string()),
                    },
                    ParameterInfo {
                        label: "beta: &str".to_string(),
                        documentation: Some("second param".to_string()),
                    },
                ],
                active_parameter: Some(1),
            },
            SignatureInfo {
                label: "fn foo(x: f64) -> bool".to_string(),
                documentation: None,
                parameters: vec![ParameterInfo {
                    label: "x: f64".to_string(),
                    documentation: None,
                }],
                active_parameter: Some(0),
            },
        ],
        active_signature: Some(0),
        active_parameter: Some(0),
    };

    sig.open(1, BufferId(1), 0, (4, 12), info);
    assert!(sig.is_visible());
    assert_eq!(sig.signature_counter_label().as_deref(), Some("1/2"));
    assert_eq!(sig.active_parameter_index(), Some(1));
    assert_eq!(sig.active_parameter_info().unwrap().label, "beta: &str");
    let range = sig.active_param_char_range().unwrap();
    let active_slice: String = sig
        .active_signature_info()
        .unwrap()
        .label
        .chars()
        .skip(range.0)
        .take(range.1 - range.0)
        .collect();
    assert_eq!(active_slice, "beta: &str");

    // Cycle overload
    sig.next_signature();
    assert_eq!(sig.active_signature, 1);
    assert_eq!(sig.active_parameter_index(), Some(0));
    sig.prev_signature();
    assert_eq!(sig.active_signature, 0);

    // 1280x720 @ 1.0x: placed above caret when room exists
    let pane_1280 = [40.0, 28.0, 1240.0, 666.0];
    let caret_mid = [220.0, 320.0, 2.0, 20.0];
    let l1 = sig.layout(caret_mid, pane_1280, 1.0);
    assert!(l1.placed_above);
    assert!(l1.active_param_highlight_rect_px.is_some());
    assert_rect_inside(l1.panel_rect_px, pane_1280, "sig 1280");

    // Near top of pane -> flips below caret
    let caret_top = [220.0, 34.0, 2.0, 20.0];
    let l_top = sig.layout(caret_top, pane_1280, 1.0);
    assert!(!l_top.placed_above);
    assert!(l_top.panel_rect_px[1] >= caret_top[1] + caret_top[3]);

    // 320x200 @ 1.0x narrow viewport clamps cleanly
    let pane_small = [0.0, 28.0, 320.0, 146.0];
    let caret_small = [280.0, 120.0, 2.0, 20.0];
    let l_small = sig.layout(caret_small, pane_small, 1.0);
    assert_rect_inside(l_small.panel_rect_px, pane_small, "sig 320x200");

    // 2.0x HiDPI
    let pane_2x = [80.0, 56.0, 2480.0, 1332.0];
    let caret_2x = [440.0, 640.0, 4.0, 40.0];
    let l_2x = sig.layout(caret_2x, pane_2x, 2.0);
    assert_rect_inside(l_2x.panel_rect_px, pane_2x, "sig 2.0x");
    assert!(l_2x.line_height_px > l1.line_height_px);

    sig.close();
    assert!(!sig.is_visible());
}

#[test]
fn problems_panel_filtering_hit_testing_and_responsive_layouts() {
    let mut store = DiagnosticStore::new();
    let file_a = PathBuf::from("/tmp/lumen_prob_a.rs");
    let file_b = PathBuf::from("/tmp/lumen_prob_b.rs");
    store.replace_for_path(
        &file_a,
        vec![
            DiagnosticItem {
                line: 10,
                col_start: 4,
                col_end: 8,
                severity: DiagnosticSeverity::Warning,
                message: "unused variable `x`".to_string(),
            },
            DiagnosticItem {
                line: 2,
                col_start: 1,
                col_end: 5,
                severity: DiagnosticSeverity::Error,
                message: "mismatched types".to_string(),
            },
        ],
    );
    store.replace_for_path(
        &file_b,
        vec![DiagnosticItem {
            line: 0,
            col_start: 0,
            col_end: 3,
            severity: DiagnosticSeverity::Info,
            message: "consider renaming".to_string(),
        }],
    );

    let all = store.all_entries();
    assert_eq!(all.len(), 3);
    // Errors sort before warnings and info.
    assert_eq!(all[0].item.severity, DiagnosticSeverity::Error);
    assert_eq!(all[1].item.severity, DiagnosticSeverity::Warning);
    assert_eq!(all[2].item.severity, DiagnosticSeverity::Info);

    let mut panel = ProblemsPanelState::new();
    panel.visible = true;
    panel.active_tab = BottomPanelTab::Problems;
    panel.sync_from_store(&store);
    assert_eq!(panel.problems_tab_label(), "Problems (1/1)");
    assert_eq!(panel.filtered_len(), 3);

    panel.set_filter(DiagnosticSeverityFilter::Errors);
    assert_eq!(panel.filtered_len(), 1);
    assert_eq!(
        panel.activate_selected(),
        ProblemsAction::JumpToDiagnostic {
            path: lumen_core::normalize_path(&file_a),
            line: 2,
            col: 1,
        }
    );

    panel.set_filter(DiagnosticSeverityFilter::All);
    panel.set_query("unused");
    assert_eq!(panel.filtered_len(), 1);
    panel.set_query("");
    assert_eq!(panel.filtered_len(), 3);

    // 1280x720, 320x200, and 2.0x HiDPI layouts + hit testing
    for (rect, scale, tag) in [
        ([240.0, 480.0, 1040.0, 214.0], 1.0, "1280x720"),
        ([0.0, 110.0, 320.0, 90.0], 1.0, "320x200"),
        ([480.0, 960.0, 2080.0, 428.0], 2.0, "2.0x"),
    ] {
        let layout = panel.layout(rect, scale);
        assert_rect_inside(layout.header_rect_px, rect, tag);
        assert_rect_inside(layout.list_rect_px, rect, tag);
        // Tab hit-test
        let t_hit = panel.hit_test(
            &layout,
            layout.terminal_tab_rect_px[0] + 4.0,
            layout.terminal_tab_rect_px[1] + 4.0,
        );
        assert_eq!(
            t_hit,
            Some(ProblemsHitTarget::Tab(BottomPanelTab::Terminal))
        );
        let p_hit = panel.hit_test(
            &layout,
            layout.problems_tab_rect_px[0] + 4.0,
            layout.problems_tab_rect_px[1] + 4.0,
        );
        assert_eq!(
            p_hit,
            Some(ProblemsHitTarget::Tab(BottomPanelTab::Problems))
        );

        if layout.visible_rows > 0 {
            let r_hit = panel.hit_test(
                &layout,
                layout.list_rect_px[0] + 10.0,
                layout.list_first_row_y_px + 2.0,
            );
            assert_eq!(r_hit, Some(ProblemsHitTarget::Row(0)));
        }
    }
}

#[test]
fn peek_widget_preserves_editor_line_geometry_and_handles_navigation() {
    let guard = TempDirGuard::new("peek");
    let def_file = guard.path.join("defs.rs");
    fs::write(
        &def_file,
        "line0\nline1\npub fn target_fn() {\n    body();\n}\n",
    )
    .unwrap();

    let t0 = PeekTargetItem::from_location(
        LocationTarget {
            path: def_file.clone(),
            line: 2,
            col: 7,
        },
        Some(&guard.path),
        1,
        2,
    );
    let t1 = PeekTargetItem::from_location_with_text(
        LocationTarget {
            path: guard.path.join("other.rs"),
            line: 0,
            col: 4,
        },
        Some(&guard.path),
        "fn second_ref() {}\n",
        0,
        1,
    );

    assert_eq!(t0.label, "defs.rs:3");
    assert_eq!(t0.preview_lines.len(), 4);
    assert_eq!(t0.preview_start_line, 1);

    let mut peek = PeekWidgetState::new();
    peek.open(PeekMode::References, 1, 2, vec![t0.clone(), t1.clone()]);
    assert!(peek.is_visible());
    assert_eq!(peek.title_label(), "References (2 results)");

    // Verify EditorView's pixel_to_line_col_in_pane remains unmodified (uniform line height)
    let view = EditorView::new(1280, 720, 1.0);
    let metrics = view.metrics(50);
    let pane = &metrics.panes[0];
    let doc = lumen_core::Document::from_text("a\nb\nc\nd\ne\n");
    let pos_before = view.pixel_to_line_col_in_pane(
        pane,
        0.0,
        &doc,
        (pane.text_origin_x_px + 2.0) as f64,
        (pane.editor_top_y_px + 48.0) as f64,
    );

    let anchor_line_rect = [
        pane.editor[0],
        pane.editor_top_y_px + 28.0,
        pane.editor[2],
        20.0,
    ];
    for (pane_rect, anchor, scale, tag) in [
        (pane.editor, anchor_line_rect, 1.0, "1280x720"),
        (
            [0.0, 28.0, 320.0, 146.0],
            [0.0, 40.0, 320.0, 20.0],
            1.0,
            "320x200",
        ),
        (
            [120.0, 56.0, 2440.0, 1332.0],
            [120.0, 112.0, 2440.0, 40.0],
            2.0,
            "2.0x",
        ),
    ] {
        let layout = peek.layout(anchor, pane_rect, scale);
        assert_rect_inside(layout.card_rect_px, pane_rect, tag);
        assert_eq!(layout.preview_line_height_px, 20.0 * scale);
        assert!(layout.target_line_highlight_rect_px.is_some());
        if layout.visible_target_rows > 0 {
            let hit = peek.hit_test_target_row(
                &layout,
                layout.list_rect_px[0] + 4.0,
                layout.list_first_row_y_px + 2.0,
            );
            assert_eq!(hit, Some(0));
        }
    }

    let pos_after = view.pixel_to_line_col_in_pane(
        pane,
        0.0,
        &doc,
        (pane.text_origin_x_px + 2.0) as f64,
        (pane.editor_top_y_px + 48.0) as f64,
    );
    assert_eq!(pos_before, pos_after);

    assert_eq!(peek.move_down(10), PeekAction::Redraw);
    assert_eq!(peek.selected_index, 1);
    assert_eq!(peek.handle_enter(), PeekAction::JumpToTarget(t1.target));
    assert!(!peek.is_visible());

    peek.open(PeekMode::Definition, 0, 0, vec![t0]);
    assert_eq!(peek.handle_escape(), PeekAction::Closed);
    assert!(!peek.is_visible());
}

#[test]
fn hierarchy_popup_toggles_direction_expands_nodes_and_layouts() {
    let root = HierarchyItemInfo {
        name: "process".to_string(),
        kind_tag: "fn",
        detail: Some("fn()".to_string()),
        target: LocationTarget {
            path: PathBuf::from("/tmp/h_root.rs"),
            line: 5,
            col: 3,
        },
        selection_line: 5,
        selection_col_utf16: 3,
        children: Vec::new(),
    };
    let caller = HierarchyItemInfo {
        name: "main".to_string(),
        kind_tag: "fn",
        detail: None,
        target: LocationTarget {
            path: PathBuf::from("/tmp/h_main.rs"),
            line: 1,
            col: 3,
        },
        selection_line: 1,
        selection_col_utf16: 3,
        children: Vec::new(),
    };

    let mut popup = HierarchyPopupState::new();
    popup.open_with_roots(
        HierarchyKind::Call,
        HierarchyDirection::IncomingOrSupertypes,
        vec![root.clone()],
    );
    assert!(popup.is_visible());
    assert_eq!(popup.title(), "Call Hierarchy — Incoming");
    assert_eq!(popup.rows.len(), 1);

    // Expanding triggers RequestChildren
    match popup.toggle_expand_selected() {
        HierarchyAction::RequestChildren { item, direction } => {
            assert_eq!(item.name, "process");
            assert_eq!(direction, HierarchyDirection::IncomingOrSupertypes);
        }
        other => panic!("expected RequestChildren, got {other:?}"),
    }
    popup.apply_children_response(vec![caller]);
    assert_eq!(popup.rows.len(), 2);
    assert_eq!(popup.rows[1].depth, 1);
    assert_eq!(popup.rows[1].item.name, "main");

    // Toggle direction -> SwitchDirection
    match popup.toggle_direction() {
        HierarchyAction::SwitchDirection {
            root_item,
            direction,
        } => {
            assert_eq!(root_item.unwrap().name, "process");
            assert_eq!(direction, HierarchyDirection::OutgoingOrSubtypes);
        }
        other => panic!("expected SwitchDirection, got {other:?}"),
    }
    assert_eq!(popup.title(), "Call Hierarchy — Outgoing");

    for (vp, scale, tag) in [
        ([0.0, 0.0, 1280.0, 720.0], 1.0, "1280x720"),
        ([0.0, 0.0, 320.0, 200.0], 1.0, "320x200"),
        ([0.0, 0.0, 2560.0, 1440.0], 2.0, "2.0x"),
    ] {
        let layout = popup.layout(vp, scale);
        assert_rect_inside(layout.panel_rect_px, vp, tag);
        let tab0 = layout.direction_tabs_px[0];
        assert_eq!(
            popup.hit_test(&layout, tab0[0] + 4.0, tab0[1] + 4.0),
            Some(HierarchyHitTarget::DirectionTab(
                HierarchyDirection::IncomingOrSupertypes
            ))
        );
    }

    assert_eq!(popup.move_down(10), HierarchyAction::None);
    assert_eq!(popup.handle_enter(), HierarchyAction::JumpTo(root.target));
    assert!(!popup.is_visible());
}

#[test]
fn palette_workspace_symbols_hash_prefix_and_preserves_recent_workspaces() {
    let mut index = WorkspaceIndex::new(PathBuf::from("."));
    let mut palette = PaletteState::new();

    // Preserve PaletteMode::RecentWorkspaces variant
    assert_ne!(PaletteMode::WorkspaceSymbols, PaletteMode::RecentWorkspaces);

    palette.open(PaletteMode::Files, &mut index);
    let act = palette.handle_text("#", &mut index);
    assert_eq!(act, PaletteAction::Redraw);
    assert_eq!(palette.mode(), PaletteMode::WorkspaceSymbols);
    assert!(palette.entered_via_prefix());

    // Empty backspace returns to Files
    assert_eq!(palette.handle_backspace(&mut index), PaletteAction::Redraw);
    assert_eq!(palette.mode(), PaletteMode::Files);

    // Re-enter via `#foo`
    assert_eq!(
        palette.handle_text("#foo", &mut index),
        PaletteAction::Redraw
    );
    assert_eq!(palette.mode(), PaletteMode::WorkspaceSymbols);
    assert_eq!(palette.query(), "foo");

    palette.set_workspace_symbols(vec![
        WorkspaceSymbolItem {
            name: "bar_helper".to_string(),
            kind_tag: "fn",
            container_name: Some("utils".to_string()),
            target: LocationTarget {
                path: PathBuf::from("/tmp/utils.rs"),
                line: 4,
                col: 3,
            },
        },
        WorkspaceSymbolItem {
            name: "foo_compute".to_string(),
            kind_tag: "fn",
            container_name: Some("engine".to_string()),
            target: LocationTarget {
                path: PathBuf::from("/tmp/engine.rs"),
                line: 12,
                col: 7,
            },
        },
    ]);

    assert_eq!(palette.match_count(), 1);
    assert_eq!(
        palette.selected_workspace_symbol().unwrap().name,
        "foo_compute"
    );

    // Layout at 1280x720, 320x200, 2.0x HiDPI
    for (w, h, scale) in [
        (1280.0, 720.0, 1.0),
        (320.0, 200.0, 1.0),
        (2560.0, 1440.0, 2.0),
    ] {
        let layout = palette.layout(w, h, scale).unwrap();
        assert_rect_inside(layout.panel_rect_px, [0.0, 0.0, w, h], "palette");
    }

    assert_eq!(
        palette.handle_enter(),
        PaletteAction::OpenWorkspaceSymbol {
            path: PathBuf::from("/tmp/engine.rs"),
            line: 12,
            col: 7,
        }
    );
    assert!(!palette.is_open());
}

#[test]
fn semantic_tokens_legend_and_merge_overlay() {
    let legend = SemanticTokenLegend {
        token_types: vec![
            "keyword".to_string(),
            "function".to_string(),
            "variable".to_string(),
        ],
        token_modifiers: vec!["declaration".to_string(), "constant".to_string()],
    };
    assert_eq!(
        legend.map_highlight_kind(0, 0),
        Some(HighlightKind::Keyword)
    );
    assert_eq!(
        legend.map_highlight_kind(1, 0),
        Some(HighlightKind::Function)
    );
    assert_eq!(
        legend.map_highlight_kind(2, 0b10),
        Some(HighlightKind::NumberConstant)
    );

    let base = vec![
        (0..4, HighlightKind::Keyword),
        (4..12, HighlightKind::Variable),
    ];
    let overlay = vec![SemanticTokenSpan {
        start_byte: 5,
        end_byte: 9,
        kind: HighlightKind::Function,
    }];
    let merged = merge_semantic_tokens(&base, &overlay);
    assert_eq!(
        merged,
        vec![
            (0..4, HighlightKind::Keyword),
            (4..5, HighlightKind::Variable),
            (5..9, HighlightKind::Function),
            (9..12, HighlightKind::Variable),
        ]
    );

    // Line-local overlay
    let doc_spans = vec![SemanticTokenSpan {
        start_byte: 15,
        end_byte: 19,
        kind: HighlightKind::Type,
    }];
    let line_merged = merge_semantic_tokens_for_line(&base, 10, 12, &doc_spans);
    assert_eq!(
        line_merged,
        vec![
            (0..4, HighlightKind::Keyword),
            (4..5, HighlightKind::Variable),
            (5..9, HighlightKind::Type),
            (9..12, HighlightKind::Variable),
        ]
    );
}

#[test]
fn peek_widget_narrow_split_pane_clamps_safely_without_panic() {
    let mut peek = PeekWidgetState::new();
    peek.open(
        PeekMode::Definition,
        0,
        0,
        vec![PeekTargetItem::from_location_with_text(
            LocationTarget {
                path: PathBuf::from("/tmp/narrow.rs"),
                line: 0,
                col: 0,
            },
            None,
            "fn narrow() {}\n",
            0,
            1,
        )],
    );

    for (pane_w, scale) in [
        (0.0f32, 1.0f32),
        (40.0, 1.0),
        (120.0, 1.0),
        (136.0, 1.0),
        (272.0, 2.0),
    ] {
        let layout = peek.layout([0.0, 20.0, 2.0, 20.0], [0.0, 0.0, pane_w, 180.0], scale);
        assert!(layout.card_rect_px[2] >= 1.0);
        assert!(layout.preview_rect_px[2] >= 0.0);
        assert!(layout.list_rect_px[2] >= 0.0);
        assert!(
            layout.preview_rect_px[2] + layout.divider_rect_px[2] + layout.list_rect_px[2]
                <= layout.card_rect_px[2] + 0.5
        );
    }
}

#[test]
fn signature_help_short_param_label_skips_function_name_and_prefix_matches() {
    let mut sig = SignatureHelpState::new();
    sig.open(
        1,
        BufferId(1),
        0,
        (0, 10),
        SignatureHelpInfo {
            signatures: vec![SignatureInfo {
                label: "fn add(alpha: i32, a: i32) -> Result<a, i32>".to_string(),
                documentation: None,
                parameters: vec![
                    ParameterInfo {
                        label: "alpha".to_string(),
                        documentation: None,
                    },
                    ParameterInfo {
                        label: "a".to_string(),
                        documentation: None,
                    },
                ],
                active_parameter: Some(1),
            }],
            active_signature: Some(0),
            active_parameter: Some(1),
        },
    );

    // Must match `a` at parameter index 1 (`a: i32`, char 19..20), NOT inside `add` or `alpha`.
    assert_eq!(sig.active_param_char_range(), Some((19, 20)));

    // Also verify when short parameter `a` is the first parameter right after `(`.
    sig.open(
        2,
        BufferId(1),
        0,
        (0, 10),
        SignatureHelpInfo {
            signatures: vec![SignatureInfo {
                label: "fn add(a: i32, b: i32) -> i32".to_string(),
                documentation: None,
                parameters: vec![
                    ParameterInfo {
                        label: "a".to_string(),
                        documentation: None,
                    },
                    ParameterInfo {
                        label: "b".to_string(),
                        documentation: None,
                    },
                ],
                active_parameter: Some(0),
            }],
            active_signature: Some(0),
            active_parameter: Some(0),
        },
    );
    assert_eq!(sig.active_param_char_range(), Some((7, 8)));
}
