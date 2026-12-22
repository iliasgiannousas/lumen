use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{
    BufferId, BufferManager, DEFAULT_SPLIT_RATIO, Document, Language, MAX_SPLIT_RATIO,
    MIN_SPLIT_RATIO, PaneState, PaneViewState, Selection, SplitAxis, WorkspaceLayoutState,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_m7_pane_{prefix}_{}_{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn buffer_id_lifecycle_dedup_iteration_order_and_errors() {
    let dir = TempDirGuard::new("lifecycle");
    let file_a = dir.path().join("a.rs");
    let file_b = dir.path().join("b.rs");
    let missing = dir.path().join("missing.rs");
    fs::write(&file_a, "fn a() {}\n").unwrap();
    fs::write(&file_b, "fn b() {}\n").unwrap();

    let mut bm = BufferManager::new();
    let id1 = bm.buffer_ids()[0];
    assert_eq!(id1, BufferId(1));
    assert_eq!(id1.raw(), 1);
    assert_eq!(bm.len(), 1);
    assert!(!bm.is_empty());

    let (id_a, already_a) = bm.open_or_focus_with_status(&file_a).unwrap();
    assert!(!already_a);
    assert_eq!(id_a, BufferId(2));

    let (id_b, already_b) = bm.open_or_focus_with_status(&file_b).unwrap();
    assert!(!already_b);
    assert_eq!(id_b, BufferId(3));

    // Path lookup & deduplication via normalized path.
    assert_eq!(bm.find_by_path(&file_a), Some(id_a));
    assert_eq!(bm.find_by_path(&dir.path().join("sub/../a.rs")), Some(id_a));
    assert_eq!(bm.find_by_path(&missing), None);

    let (id_a_again, already_again) = bm
        .open_or_focus_with_status(dir.path().join("./a.rs"))
        .unwrap();
    assert!(already_again);
    assert_eq!(id_a_again, id_a);
    assert_eq!(bm.len(), 3);

    // IO error leaves state unchanged and does not consume BufferId.
    let err = bm.open_or_focus(&missing).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert_eq!(bm.len(), 3);

    let id_u = bm.new_untitled();
    assert_eq!(id_u, BufferId(4));

    // iter() preserves insertion order.
    let iterated: Vec<BufferId> = bm.iter().map(|(id, _)| id).collect();
    assert_eq!(iterated, vec![id1, id_a, id_b, id_u]);

    // Closing middle buffer removes it without reordering remaining buffers.
    let removed = bm.close_buffer(id_a).unwrap();
    assert_eq!(removed.path(), Some(file_a.as_path()));
    assert!(!bm.contains(id_a));
    assert_eq!(bm.buffer_ids(), &[id1, id_b, id_u]);

    // Next allocated BufferId remains strictly monotonic.
    let (id_a_reopened, already_reopened) = bm.open_or_focus_with_status(&file_a).unwrap();
    assert!(!already_reopened);
    assert_eq!(id_a_reopened, BufferId(5));
}

#[test]
fn pane_state_tab_operations_and_view_state_save_restore() {
    let mut pane = PaneState::new(0, BufferId(1));
    assert_eq!(pane.active_buffer_id(), BufferId(1));
    assert_eq!(pane.close_tab(0), None);

    pane.open_or_focus_tab(BufferId(2));
    assert_eq!(pane.tabs, vec![BufferId(1), BufferId(2)]);
    assert_eq!(pane.active_tab, 1);

    // Re-opening BufferId(1) focuses existing tab rather than duplicating.
    pane.open_or_focus_tab(BufferId(1));
    assert_eq!(pane.tabs, vec![BufferId(1), BufferId(2)]);
    assert_eq!(pane.active_tab, 0);

    pane.open_or_focus_tab(BufferId(3));
    assert_eq!(pane.tabs, vec![BufferId(1), BufferId(2), BufferId(3)]);
    assert_eq!(pane.active_tab, 2);
    assert_eq!(pane.next_tab(), 0);
    assert_eq!(pane.prev_tab(), 2);
    assert!(pane.switch_to(1));
    assert!(!pane.switch_to(99));

    // Save view state, mutate document to be shorter, then restore.
    let mut doc = Document::from_text("hello world\nsecond line");
    doc.set_cursor_char(6, false);
    doc.set_cursor_char(17, true);
    pane.save_view_state(BufferId(2), &doc, 120.5);
    assert_eq!(
        pane.view_states.get(&BufferId(2)),
        Some(&PaneViewState {
            scroll_y: 120.5,
            cursor: 17,
            selection_anchor: Some(6),
            selections: vec![Selection::new(6, 17)],
            primary_index: 0,
        })
    );

    // Shorten document below saved cursor/anchor.
    let mut short_doc = Document::from_text("hi");
    let restored_scroll = pane.restore_view_state(BufferId(2), &mut short_doc);
    assert_eq!(restored_scroll, 120.5);
    assert_eq!(short_doc.cursor_char(), 2);
    assert_eq!(short_doc.selection_anchor(), None);
    assert_eq!(short_doc.selection_range(), None);

    // Missing view state restores default (cursor 0, no selection, scroll 0.0).
    let scroll_missing = pane.restore_view_state(BufferId(99), &mut short_doc);
    assert_eq!(scroll_missing, 0.0);
    assert_eq!(short_doc.cursor_char(), 0);
    assert_eq!(short_doc.selection_anchor(), None);

    // Closing tab removes its saved view state too.
    assert_eq!(pane.close_tab(1), Some(BufferId(2)));
    assert!(!pane.view_states.contains_key(&BufferId(2)));
    assert_eq!(pane.tabs, vec![BufferId(1), BufferId(3)]);
}

#[test]
fn split_copies_active_buffer_and_view_state_and_clamps_ratio() {
    let mut bm = BufferManager::from_document(Document::from_text("line1\nline2\nline3"));
    let buf1 = bm.buffer_ids()[0];
    let buf2 = bm.new_untitled();

    {
        let doc = bm.get_mut(buf1).unwrap();
        doc.set_cursor_char(2, false);
        doc.set_cursor_char(9, true);
    }

    let mut layout = WorkspaceLayoutState::new(buf1);
    assert!(!layout.is_split());
    assert_eq!(layout.active_pane_index(), 0);
    assert!(layout.focus_pane(0));
    assert!(!layout.focus_pane(1));
    assert!(!layout.focus_other_pane());
    assert!(!layout.switch_orientation());

    layout
        .active_pane_mut()
        .save_view_state(buf1, bm.get(buf1).unwrap(), 48.0);
    layout.active_pane_mut().open_or_focus_tab(buf2);
    assert!(layout.active_pane_mut().switch_to(0));

    layout.split(SplitAxis::Vertical);
    assert!(layout.is_split());
    assert_eq!(layout.active_pane_index(), 1);
    assert_eq!(layout.active_buffer_id(), buf1);

    let p0 = layout.pane(0).unwrap();
    let p1 = layout.pane(1).unwrap();
    assert_eq!(p0.tabs, vec![buf1, buf2]);
    assert_eq!(p1.tabs, vec![buf1]);
    assert_eq!(p1.active_tab, 0);
    assert_eq!(
        p1.view_states.get(&buf1),
        Some(&PaneViewState {
            scroll_y: 48.0,
            cursor: 9,
            selection_anchor: Some(2),
            selections: vec![Selection::new(2, 9)],
            primary_index: 0,
        })
    );

    // Splitting again updates axis without losing panes or tabs.
    layout.pane_mut(1).unwrap().open_or_focus_tab(buf2);
    layout.split(SplitAxis::Horizontal);
    match &layout {
        WorkspaceLayoutState::Split {
            axis, ratio, panes, ..
        } => {
            assert_eq!(*axis, SplitAxis::Horizontal);
            assert_eq!(*ratio, DEFAULT_SPLIT_RATIO);
            assert_eq!(panes[0].tabs, vec![buf1, buf2]);
            assert_eq!(panes[1].tabs, vec![buf1, buf2]);
        }
        WorkspaceLayoutState::Single(_) => panic!("expected Split"),
    }

    assert!(layout.switch_orientation());
    assert!(matches!(
        layout,
        WorkspaceLayoutState::Split {
            axis: SplitAxis::Vertical,
            ..
        }
    ));

    // Ratio clamping and non-finite sanitization.
    for (input, expected) in [
        (0.0, MIN_SPLIT_RATIO),
        (-3.5, MIN_SPLIT_RATIO),
        (0.2, 0.2),
        (0.65, 0.65),
        (0.8, 0.8),
        (1.0, MAX_SPLIT_RATIO),
        (42.0, MAX_SPLIT_RATIO),
        (f32::NAN, DEFAULT_SPLIT_RATIO),
        (f32::INFINITY, DEFAULT_SPLIT_RATIO),
        (f32::NEG_INFINITY, DEFAULT_SPLIT_RATIO),
    ] {
        layout.set_ratio(input);
        let WorkspaceLayoutState::Split { ratio, .. } = layout else {
            unreachable!();
        };
        assert_eq!(ratio, expected, "input={input}");
    }

    // Focus switching.
    assert!(layout.focus_pane(0));
    assert_eq!(layout.active_pane_index(), 0);
    assert!(!layout.focus_pane(2));
    assert!(layout.focus_other_pane());
    assert_eq!(layout.active_pane_index(), 1);
    assert!(layout.focus_other_pane());
    assert_eq!(layout.active_pane_index(), 0);
}

#[test]
fn close_active_pane_retains_dirty_buffers_and_reports_clean_unreferenced() {
    let mut bm = BufferManager::new();
    let shared_id = bm.buffer_ids()[0];
    let dirty_closing_only = bm.new_untitled();
    let clean_closing_only = bm.new_untitled();
    let clean_surviving_only = bm.new_untitled();

    bm.get_mut(dirty_closing_only)
        .unwrap()
        .insert_str("unsaved work");
    assert!(bm.get(dirty_closing_only).unwrap().is_dirty());
    assert!(!bm.get(clean_closing_only).unwrap().is_dirty());

    let mut layout = WorkspaceLayoutState::new(shared_id);
    layout
        .active_pane_mut()
        .open_or_focus_tab(clean_surviving_only);
    layout.active_pane_mut().switch_to(0);

    layout.split(SplitAxis::Vertical);
    assert_eq!(layout.active_pane_index(), 1);
    {
        let p1 = layout.pane_mut(1).unwrap();
        p1.open_or_focus_tab(dirty_closing_only);
        p1.save_view_state(
            dirty_closing_only,
            bm.get(dirty_closing_only).unwrap(),
            77.0,
        );
        p1.open_or_focus_tab(clean_closing_only);
    }

    // Closing pane 1 retains dirty_closing_only in surviving pane 0 and returns clean_closing_only.
    let unreferenced_clean = layout.close_active_pane(&bm);
    assert!(!layout.is_split());
    assert_eq!(unreferenced_clean, vec![clean_closing_only]);
    for id in unreferenced_clean {
        bm.close_buffer(id);
    }
    assert!(!bm.contains(clean_closing_only));
    assert!(bm.contains(dirty_closing_only));

    let surviving = layout.active_pane();
    assert_eq!(surviving.id, 0);
    assert_eq!(
        surviving.tabs,
        vec![shared_id, clean_surviving_only, dirty_closing_only]
    );
    assert_eq!(
        surviving.view_states.get(&dirty_closing_only),
        Some(&PaneViewState {
            scroll_y: 77.0,
            cursor: 12,
            selection_anchor: None,
            selections: vec![Selection::caret(12)],
            primary_index: 0,
        })
    );

    // Also test closing pane 0 when pane 0 is active and pane 1 survives.
    let dirty_in_p0 = bm.new_untitled();
    bm.get_mut(dirty_in_p0).unwrap().insert_str("keep me");
    layout.split(SplitAxis::Horizontal);
    assert!(layout.focus_pane(0));
    layout.pane_mut(0).unwrap().open_or_focus_tab(dirty_in_p0);

    let unreferenced = layout.close_active_pane(&bm);
    assert!(!layout.is_split());
    // shared_id is still in surviving pane 1, so only clean_surviving_only and dirty_closing_only
    // (if clean? no, dirty_closing_only is dirty!) are retained; clean_surviving_only is returned.
    assert_eq!(unreferenced, vec![clean_surviving_only]);
    let surviving2 = layout.active_pane();
    assert_eq!(surviving2.id, 0);
    assert!(surviving2.tabs.contains(&shared_id));
    assert!(surviving2.tabs.contains(&dirty_closing_only));
    assert!(surviving2.tabs.contains(&dirty_in_p0));
    assert!(!surviving2.tabs.contains(&clean_surviving_only));
}

#[test]
fn close_tab_in_active_pane_respects_sibling_pane_and_last_tab_invariant() {
    let mut bm = BufferManager::new();
    let id1 = bm.buffer_ids()[0];
    let id2 = bm.new_untitled();
    bm.get_mut(id1).unwrap().insert_str("shared");

    let mut layout = WorkspaceLayoutState::new(id1);
    layout.active_pane_mut().open_or_focus_tab(id2);
    layout.active_pane_mut().switch_to(0); // id1 active in pane 0
    layout.split(SplitAxis::Vertical); // pane 1 has [id1], active_pane = 1

    // Close id1 in pane 1 (the last tab in pane 1):
    // - pane 1 gets a fresh untitled buffer (tabs.len() == 1)
    // - id1 is still open in pane 0, so still_open_elsewhere == true and BufferManager keeps id1!
    let out1 = layout.close_tab_in_active_pane(&mut bm);
    assert_eq!(out1.closed_buffer_id, id1);
    assert!(out1.still_open_elsewhere);
    assert!(out1.replaced_with_untitled);
    assert!(out1.closed_doc.is_none());
    assert!(bm.contains(id1));
    assert_eq!(layout.pane(1).unwrap().tabs.len(), 1);
    let fresh_id = layout.pane(1).unwrap().active_buffer_id();
    assert_ne!(fresh_id, id1);
    assert!(bm.contains(fresh_id));

    // Switch to pane 0 ([id1, id2], active=0 -> id1) and close id1 there:
    // now !still_open_elsewhere, so BufferManager closes id1 and returns Some(doc).
    assert!(layout.focus_pane(0));
    let out2 = layout.close_tab_in_active_pane(&mut bm);
    assert_eq!(out2.closed_buffer_id, id1);
    assert!(!out2.still_open_elsewhere);
    assert!(!out2.replaced_with_untitled);
    assert_eq!(
        out2.closed_doc.as_ref().map(Document::text).as_deref(),
        Some("shared")
    );
    assert!(!bm.contains(id1));
    assert_eq!(layout.active_buffer_id(), id2);
}

#[test]
fn shared_buffer_edits_sync_and_clamp_pane_views_safely() {
    let mut bm = BufferManager::from_document(Document::from_text_with_language(
        "fn main() {\r\n    let x = 1;\r\n    let y = 2;\r\n}\r\n",
        Language::Rust,
    ));
    let id = bm.buffer_ids()[0];

    let mut layout = WorkspaceLayoutState::new(id);
    layout.split(SplitAxis::Vertical);

    // Pane 0 has cursor & selection near the end of the file, plus negative/NaN test later.
    let end_pos = bm.get(id).unwrap().len_chars();
    layout.pane_mut(0).unwrap().view_states.insert(
        id,
        PaneViewState {
            scroll_y: 200.0,
            cursor: end_pos,
            selection_anchor: Some(end_pos.saturating_sub(4)),
            ..Default::default()
        },
    );

    // Pane 1 deletes most of the buffer, leaving CRLF at the end: "a\r\nb".
    {
        let doc = bm.get_mut(id).unwrap();
        doc.select_all();
        doc.insert_str("a\r\nb");
        assert!(doc.is_dirty());
        assert!(doc.tree().is_some());
    }

    // Both panes reference the exact same live Document in BufferManager.
    assert_eq!(
        bm.get(layout.pane(0).unwrap().active_buffer_id())
            .unwrap()
            .text(),
        "a\r\nb"
    );
    assert_eq!(
        bm.get(layout.pane(1).unwrap().active_buffer_id())
            .unwrap()
            .text(),
        "a\r\nb"
    );

    // Set pane 0's cursor & anchor to index 2 (between '\r' and '\n') and negative/NaN scroll_y.
    layout.pane_mut(0).unwrap().view_states.insert(
        id,
        PaneViewState {
            scroll_y: -15.0,
            cursor: 2,
            selection_anchor: Some(2),
            ..Default::default()
        },
    );
    layout.pane_mut(1).unwrap().view_states.insert(
        id,
        PaneViewState {
            scroll_y: f32::NAN,
            cursor: 999,
            selection_anchor: Some(500),
            ..Default::default()
        },
    );

    layout.clamp_pane_views(id, bm.get(id).unwrap());

    let v0 = layout.pane(0).unwrap().view_states.get(&id).unwrap();
    assert_eq!(v0.scroll_y, 0.0);
    // Index 2 is between '\r' (1) and '\n' (2), so it snaps forward to 3.
    assert_eq!(v0.cursor, 3);
    assert_eq!(v0.selection_anchor, Some(3));

    let v1 = layout.pane(1).unwrap().view_states.get(&id).unwrap();
    assert_eq!(v1.scroll_y, 0.0);
    assert_eq!(v1.cursor, 4);
    assert_eq!(v1.selection_anchor, Some(4));

    // Restoring pane 0 view state onto Document preserves CRLF-safe cursor and scroll >= 0.
    let scroll0 = layout
        .pane(0)
        .unwrap()
        .restore_view_state(id, bm.get_mut(id).unwrap());
    assert_eq!(scroll0, 0.0);
    assert_eq!(bm.get(id).unwrap().cursor_char(), 3);
    assert_eq!(bm.get(id).unwrap().line_col(), (1, 0));

    // Undo in active pane restores original text and tree for both panes.
    assert!(bm.get_mut(id).unwrap().undo());
    assert!(bm.get(id).unwrap().text().contains("fn main()"));
}
