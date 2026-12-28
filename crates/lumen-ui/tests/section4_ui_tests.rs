use std::path::PathBuf;

use lumen_core::git::GitFileStatusKind;
use lumen_core::git_diff::compute_hunks;
use lumen_core::git_scm::{GitFileEntry, GitStatusReport, GitStatusSection};
use lumen_ui::diff_view::{
    InlineHunkDiffAction, InlineHunkDiffLayout, InlineHunkDiffState, SideBySideDiffHitTarget,
    SideBySideDiffLayout, SideBySideDiffState,
};
use lumen_ui::editor_view::{EditorView, LINE_HEIGHT_LOGICAL};
use lumen_ui::scm_panel::{
    SourceControlHitTarget, SourceControlPanelLayout, SourceControlPanelState,
    SourceControlRowViewKind,
};

fn sample_report() -> GitStatusReport {
    GitStatusReport {
        repo_root: PathBuf::from("/tmp/repo"),
        branch: Some("main".to_string()),
        head_oid: Some("abc1234".to_string()),
        upstream: Some("origin/main".to_string()),
        ahead: 1,
        behind: 2,
        has_commits: true,
        conflicted: vec![GitFileEntry {
            path: "src/conflict.rs".to_string(),
            orig_path: None,
            kind: GitFileStatusKind::Conflicted,
            index_status: 'U',
            worktree_status: 'U',
            staged: false,
            unstaged: true,
        }],
        staged: vec![GitFileEntry {
            path: "src/lib.rs".to_string(),
            orig_path: None,
            kind: GitFileStatusKind::Added,
            index_status: 'A',
            worktree_status: ' ',
            staged: true,
            unstaged: false,
        }],
        changes: vec![GitFileEntry {
            path: "src/main.rs".to_string(),
            orig_path: None,
            kind: GitFileStatusKind::Modified,
            index_status: ' ',
            worktree_status: 'M',
            staged: false,
            unstaged: true,
        }],
        untracked: vec![GitFileEntry {
            path: "notes.txt".to_string(),
            orig_path: None,
            kind: GitFileStatusKind::Untracked,
            index_status: '?',
            worktree_status: '?',
            staged: false,
            unstaged: true,
        }],
    }
}

fn rect_center(rect: [f32; 4]) -> (f32, f32) {
    (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5)
}

fn assert_rect_valid_and_inside(inner: [f32; 4], outer: [f32; 4], label: &str) {
    assert!(
        inner[2] >= 0.0 && inner[3] >= 0.0,
        "{label} negative size: {inner:?}"
    );
    assert!(
        inner[0] >= outer[0] - 0.5
            && inner[1] >= outer[1] - 0.5
            && inner[0] + inner[2] <= outer[0] + outer[2] + 0.5
            && inner[1] + inner[3] <= outer[1] + outer[3] + 0.5,
        "{label} {inner:?} exceeds outer {outer:?}"
    );
}

#[test]
fn scm_panel_state_commit_editing_and_section_collapse() {
    let mut state = SourceControlPanelState::new();
    assert!(!state.can_commit());

    state.set_report(Some(sample_report()));
    assert_eq!(state.branch_label(), "main ↑1↓2");
    assert_eq!(state.rows().len(), 8); // 4 headers + 4 files
    assert!(!state.can_commit());

    state.insert_text("feat: add\ngit");
    assert_eq!(state.commit_message(), "feat: addgit");
    assert!(state.can_commit());

    assert!(state.move_cursor_left());
    assert!(state.move_cursor_left());
    assert!(state.move_cursor_left());
    state.insert_text(" ");
    assert_eq!(state.commit_message(), "feat: add git");
    assert!(state.backspace());
    assert_eq!(state.commit_message(), "feat: addgit");
    assert!(state.move_cursor_home());
    assert!(state.delete());
    assert_eq!(state.commit_message(), "eat: addgit");
    assert!(state.move_cursor_end());

    state.set_busy(true);
    assert!(!state.can_commit());
    state.set_busy(false);

    state.toggle_section(GitStatusSection::Changes);
    assert!(state.is_section_collapsed(GitStatusSection::Changes));
    assert_eq!(state.rows().len(), 7);
    state.toggle_section(GitStatusSection::Changes);
    assert!(!state.is_section_collapsed(GitStatusSection::Changes));
    assert_eq!(state.rows().len(), 8);
}

#[test]
fn scm_panel_layout_and_hit_testing_across_viewports_and_hidpi() {
    let mut state = SourceControlPanelState::new();
    state.set_report(Some(sample_report()));
    state.set_commit_message("init");
    state.set_commit_input_focused(true);

    for (w, h, scale) in [(1280, 720, 1.0f32), (320, 200, 1.0f32), (1280, 720, 2.0f32)] {
        let mut view = EditorView::new(w, h, scale as f64);
        view.set_sidebar(true, 240.0);
        let metrics = view.metrics(100);
        let content_top = metrics.editor_top_y_px + 24.0 * scale;
        let layout = SourceControlPanelLayout::compute_below_y(&state, &metrics, content_top, true)
            .expect("scm layout");

        assert_rect_valid_and_inside(layout.branch_button_rect_px, layout.panel_rect_px, "branch");
        assert_rect_valid_and_inside(layout.pull_button_rect_px, layout.panel_rect_px, "pull");
        assert_rect_valid_and_inside(layout.push_button_rect_px, layout.panel_rect_px, "push");
        assert_rect_valid_and_inside(
            layout.refresh_button_rect_px,
            layout.panel_rect_px,
            "refresh",
        );
        assert_rect_valid_and_inside(
            layout.commit_input_border_rect_px,
            layout.panel_rect_px,
            "input",
        );
        assert_rect_valid_and_inside(layout.commit_button_rect_px, layout.panel_rect_px, "commit");

        let (bx, by) = rect_center(layout.branch_button_rect_px);
        assert_eq!(
            layout.hit_test(bx, by),
            Some(SourceControlHitTarget::BranchButton)
        );
        let (px, py) = rect_center(layout.pull_button_rect_px);
        assert_eq!(
            layout.hit_test(px, py),
            Some(SourceControlHitTarget::PullButton)
        );
        let (ux, uy) = rect_center(layout.push_button_rect_px);
        assert_eq!(
            layout.hit_test(ux, uy),
            Some(SourceControlHitTarget::PushButton)
        );
        let (rx, ry) = rect_center(layout.refresh_button_rect_px);
        assert_eq!(
            layout.hit_test(rx, ry),
            Some(SourceControlHitTarget::RefreshButton)
        );
        let (ix, iy) = rect_center(layout.commit_input_border_rect_px);
        assert_eq!(
            layout.hit_test(ix, iy),
            Some(SourceControlHitTarget::CommitInput)
        );
        let (cx, cy) = rect_center(layout.commit_button_rect_px);
        assert_eq!(
            layout.hit_test(cx, cy),
            Some(SourceControlHitTarget::CommitButton)
        );

        // Verify visible rows hit-testing when space allows
        for row in &layout.rows {
            assert_rect_valid_and_inside(row.rect_px, layout.panel_rect_px, "scm_row");
            if let Some(primary) = row.primary_action_rect_px {
                let (ax, ay) = rect_center(primary);
                match &row.kind {
                    SourceControlRowViewKind::SectionHeader { section, .. } => {
                        assert_eq!(
                            layout.hit_test(ax, ay),
                            Some(SourceControlHitTarget::SectionActionButton(*section))
                        );
                    }
                    SourceControlRowViewKind::FileEntry {
                        section,
                        index,
                        path,
                        ..
                    } => {
                        assert_eq!(
                            layout.hit_test(ax, ay),
                            Some(SourceControlHitTarget::FilePrimaryAction {
                                section: *section,
                                index: *index,
                                path: path.clone(),
                            })
                        );
                    }
                }
            }
            if let Some(discard) = row.discard_action_rect_px
                && let SourceControlRowViewKind::FileEntry {
                    section,
                    index,
                    path,
                    ..
                } = &row.kind
            {
                let (dx, dy) = rect_center(discard);
                assert_eq!(
                    layout.hit_test(dx, dy),
                    Some(SourceControlHitTarget::FileDiscardAction {
                        section: *section,
                        index: *index,
                        path: path.clone(),
                    })
                );
            }
        }
    }
}

#[test]
fn inline_hunk_diff_overlay_preserves_editor_geometry_and_hit_tests() {
    let old = (1..=30).map(|i| format!("old {i}\n")).collect::<String>();
    let mut new_vec: Vec<String> = (1..=30).map(|i| format!("old {i}\n")).collect();
    new_vec[2] = "new 3\n".to_string();
    new_vec[27] = "new 28\n".to_string();
    let new = new_vec.concat();
    let hunks = compute_hunks(&old, &new, 2);
    assert_eq!(hunks.len(), 2);

    let mut state = InlineHunkDiffState::default();
    assert!(state.open(
        0,
        Some(PathBuf::from("demo.rs")),
        Some("demo.rs".to_string()),
        false,
        2,
        hunks,
    ));
    assert_eq!(state.active_hunk_idx, 0);

    for (w, h, scale) in [(1280, 720, 1.0f32), (320, 200, 1.0f32), (1280, 720, 2.0f32)] {
        let view = EditorView::new(w, h, scale as f64);
        let metrics = view.metrics(30);
        let pane = &metrics.panes[0];
        let layout = InlineHunkDiffLayout::compute(&state, pane, 0.0, scale)
            .expect("inline hunk diff layout");

        assert_rect_valid_and_inside(layout.border_rect_px, pane.editor, "inline_card");
        assert!(!layout.buttons.is_empty());

        for btn in &layout.buttons {
            let (bx, by) = rect_center(btn.rect_px);
            assert_eq!(layout.hit_test(bx, by), Some(btn.action));
        }

        // Verify EditorView line height remains uniform and untouched
        assert_eq!(view.line_height_logical(), LINE_HEIGHT_LOGICAL);
    }

    // Cycling to second hunk near bottom flips card cleanly inside pane
    assert!(state.next_hunk());
    assert_eq!(state.active_hunk_idx, 1);
    let view = EditorView::new(1280, 720, 1.0);
    let metrics = view.metrics(30);
    let layout_bottom = InlineHunkDiffLayout::compute(&state, &metrics.panes[0], 0.0, 1.0)
        .expect("bottom hunk layout");
    assert_rect_valid_and_inside(
        layout_bottom.border_rect_px,
        metrics.panes[0].editor,
        "bottom_card",
    );
    assert!(
        layout_bottom
            .buttons
            .iter()
            .any(|b| b.action == InlineHunkDiffAction::StageHunk)
    );
}

#[test]
fn side_by_side_diff_layout_splits_cleanly_across_viewports_and_hidpi() {
    let old = "fn a() {}\nfn b() {}\nfn c() {}\n";
    let new = "fn a() {}\nfn b_updated() {}\nfn c() {}\nfn d() {}\n";
    let mut state = SideBySideDiffState::from_texts(
        Some(PathBuf::from("src/lib.rs")),
        "src/lib.rs",
        "HEAD",
        old,
        "Working Tree",
        new,
    );
    assert!(state.added_count >= 2);
    assert!(state.removed_count >= 1);
    assert_eq!(state.next_hunk(), Some(1));
    assert_eq!(state.next_hunk(), Some(3));
    assert_eq!(state.prev_hunk(), Some(1));

    for (w, h, scale) in [(1280, 720, 1.0f32), (320, 200, 1.0f32), (1280, 720, 2.0f32)] {
        let pane_rect = [0.0, 28.0 * scale, w as f32, (h as f32 - 54.0) * scale];
        let layout =
            SideBySideDiffLayout::compute(&state, pane_rect, scale).expect("side by side layout");

        assert_rect_valid_and_inside(layout.header_rect_px, pane_rect, "sbs_header");
        assert_rect_valid_and_inside(layout.divider_rect_px, pane_rect, "sbs_divider");

        let (cx, cy) = rect_center(layout.close_button_rect_px);
        assert_eq!(
            layout.hit_test(cx, cy),
            Some(SideBySideDiffHitTarget::CloseButton)
        );
        let (nx, ny) = rect_center(layout.next_button_rect_px);
        assert_eq!(
            layout.hit_test(nx, ny),
            Some(SideBySideDiffHitTarget::NextHunkButton)
        );
        let (px, py) = rect_center(layout.prev_button_rect_px);
        assert_eq!(
            layout.hit_test(px, py),
            Some(SideBySideDiffHitTarget::PrevHunkButton)
        );

        assert!(!layout.rows.is_empty());
        let row0 = &layout.rows[0];
        let (r0x, r0y) = rect_center(row0.row_rect_px);
        assert_eq!(
            layout.hit_test(r0x, r0y),
            Some(SideBySideDiffHitTarget::Row(0))
        );
        assert!(row0.left_rect_px[0] + row0.left_rect_px[2] <= layout.divider_rect_px[0] + 0.5);
        assert!(row0.right_rect_px[0] >= layout.divider_rect_px[0]);
    }
}
