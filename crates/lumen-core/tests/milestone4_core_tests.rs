use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use lumen_core::{
    BufferId, BufferManager, Document, MatchSpan, PaneState, SearchState, WorkspaceLayoutState,
    detect_git_branch,
};
use ropey::Rope;

static CWD_LOCK: Mutex<()> = Mutex::new(());

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_m4_{prefix}_{pid}_{id}"));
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

struct CwdGuard {
    prev: PathBuf,
    _lock: MutexGuard<'static, ()>,
}

impl CwdGuard {
    fn enter(target: &Path) -> Self {
        let lock = CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::current_dir().expect("read current_dir");
        std::env::set_current_dir(target).expect("set current_dir");
        Self { prev, _lock: lock }
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev);
    }
}

fn lock_cwd() -> MutexGuard<'static, ()> {
    CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn assert_buffer_manager_invariants(bm: &BufferManager, pane: &PaneState) {
    assert!(!bm.is_empty());
    assert!(bm.len() >= 1);
    assert_eq!(bm.buffer_ids().len(), bm.len());
    assert!(!pane.tabs.is_empty());
    assert!(pane.active_tab < pane.tabs.len());
    for &id in &pane.tabs {
        assert!(bm.contains(id), "pane references missing BufferId {id:?}");
    }

    let infos = bm.tab_infos_for(&pane.tabs, pane.active_tab);
    assert_eq!(infos.len(), pane.tabs.len());
    let mut active_count = 0usize;
    let mut seen_ids = std::collections::HashSet::new();
    for (idx, info) in infos.iter().enumerate() {
        assert_eq!(info.index, idx);
        let id = pane.tabs[idx];
        assert_eq!(info.tab_id, id.raw());
        assert!(seen_ids.insert(info.tab_id), "duplicate tab_id");
        let doc = bm.get(id).expect("doc exists for BufferId");
        assert_eq!(info.file_name, doc.file_name());
        assert_eq!(info.is_dirty, doc.is_dirty());
        assert_eq!(info.is_active, idx == pane.active_tab);
        if info.is_active {
            active_count += 1;
        }
    }
    assert_eq!(active_count, 1);
}

#[test]
fn buffer_manager_initial_states_and_new_untitled() {
    let bm_new = BufferManager::new();
    let bm_default = BufferManager::default();
    for bm in [&bm_new, &bm_default] {
        let initial_id = bm.buffer_ids()[0];
        assert_eq!(initial_id, BufferId(1));
        let pane = PaneState::new(0, initial_id);
        assert_buffer_manager_invariants(bm, &pane);
        assert_eq!(bm.len(), 1);
        let doc = bm.get(pane.active_buffer_id()).unwrap();
        assert!(doc.is_empty());
        assert_eq!(doc.file_name(), "untitled");
        assert_eq!(doc.path(), None);
        assert!(!doc.is_dirty());
    }

    let mut bm = BufferManager::from_document(Document::from_text("initial text"));
    let id0 = bm.buffer_ids()[0];
    let mut pane = PaneState::new(0, id0);
    assert_buffer_manager_invariants(&bm, &pane);
    assert_eq!(bm.len(), 1);
    assert_eq!(pane.active_tab, 0);
    assert_eq!(bm.get(id0).unwrap().text(), "initial text");
    assert!(!bm.get(id0).unwrap().is_dirty());

    let id1 = bm.new_untitled();
    pane.open_or_focus_tab(id1);
    assert_eq!(pane.active_tab, 1);
    assert_eq!(bm.len(), 2);
    assert_eq!(pane.active_buffer_id(), id1);
    assert!(id1 > id0);

    let id2 = bm.new_untitled();
    pane.open_or_focus_tab(id2);
    assert_eq!(pane.active_tab, 2);
    assert_eq!(bm.len(), 3);
    assert_eq!(pane.active_buffer_id(), id2);
    assert!(id2 > id1);

    assert_buffer_manager_invariants(&bm, &pane);
}

#[test]
fn buffer_manager_tab_navigation_wrap_around_and_switch_bounds() {
    let mut bm = BufferManager::new();
    let mut pane = PaneState::new(0, bm.buffer_ids()[0]);

    // Single-tab wrap-around and out-of-bounds switch.
    assert_eq!(pane.next_tab(), 0);
    assert_eq!(pane.prev_tab(), 0);
    assert!(pane.switch_to(0));
    assert!(!pane.switch_to(1));
    assert_eq!(pane.active_tab, 0);

    // Three tabs: forward and backward wrap-around.
    let id1 = bm.new_untitled();
    pane.open_or_focus_tab(id1);
    let id2 = bm.new_untitled();
    pane.open_or_focus_tab(id2);
    assert_eq!(bm.len(), 3);
    assert_eq!(pane.active_tab, 2);

    assert_eq!(pane.next_tab(), 0);
    assert_eq!(pane.next_tab(), 1);
    assert_eq!(pane.next_tab(), 2);
    assert_eq!(pane.next_tab(), 0);

    assert_eq!(pane.prev_tab(), 2);
    assert_eq!(pane.prev_tab(), 1);
    assert_eq!(pane.prev_tab(), 0);
    assert_eq!(pane.prev_tab(), 2);

    assert!(pane.switch_to(1));
    assert_eq!(pane.active_tab, 1);
    assert!(!pane.switch_to(3));
    assert!(!pane.switch_to(usize::MAX));
    assert_eq!(pane.active_tab, 1);
    assert_buffer_manager_invariants(&bm, &pane);
}

#[test]
fn buffer_manager_open_or_focus_dedup_and_error_handling() {
    let dir = TempDirGuard::new("bm_dedup");
    let sub = dir.path().join("sub");
    fs::create_dir_all(&sub).unwrap();
    let foo_path = dir.path().join("foo.rs");
    let bar_path = sub.join("bar.rs");
    fs::write(&foo_path, "fn foo() {}\n").unwrap();
    fs::write(&bar_path, "fn bar() {}\n").unwrap();

    let _cwd = CwdGuard::enter(dir.path());
    let mut bm = BufferManager::new();
    let mut pane = PaneState::new(0, bm.buffer_ids()[0]);

    let (foo_id, already_open) = bm
        .open_or_focus_with_status("./foo.rs")
        .expect("open ./foo.rs");
    assert!(!already_open);
    pane.open_or_focus_tab(foo_id);
    assert_eq!(pane.active_tab, 1);
    assert_eq!(bm.len(), 2);

    // Introduce unsaved edits in foo.rs; deduplication must preserve them.
    bm.get_mut(foo_id)
        .unwrap()
        .insert_str("// unsaved edit\n");
    assert!(bm.get(foo_id).unwrap().is_dirty());
    let expected_text = bm.get(foo_id).unwrap().text();

    let (bar_id, bar_already_open) = bm
        .open_or_focus_with_status("sub/bar.rs")
        .expect("open sub/bar.rs");
    assert!(!bar_already_open);
    assert_ne!(bar_id, foo_id);
    pane.open_or_focus_tab(bar_id);
    assert_eq!(pane.active_tab, 2);
    assert_eq!(bm.len(), 3);

    // Focus via relative parent traversal and canonical/absolute paths.
    let canonical_foo = fs::canonicalize(&foo_path).unwrap();
    for alias in [
        Path::new("sub/../foo.rs"),
        Path::new("././foo.rs"),
        foo_path.as_path(),
        canonical_foo.as_path(),
    ] {
        let (id, already) = bm
            .open_or_focus_with_status(alias)
            .expect("focus already open foo.rs");
        assert!(already, "expected already_open for {alias:?}");
        assert_eq!(id, foo_id);
        pane.open_or_focus_tab(id);
        assert_eq!(pane.active_tab, 1);
        assert_eq!(bm.len(), 3);
        assert!(bm.get(foo_id).unwrap().is_dirty());
        assert_eq!(bm.get(foo_id).unwrap().text(), expected_text);
        // Move away again so each alias proves it actually switches active_tab back.
        assert!(pane.switch_to(2));
    }

    // Opening a missing file must return NotFound and leave all state untouched.
    let before_len = bm.len();
    let before_ids = bm.buffer_ids().to_vec();
    let before_active = pane.active_tab;
    let before_active_id = pane.active_buffer_id();
    let before_infos = bm.tab_infos_for(&pane.tabs, pane.active_tab);

    let err = bm.open_or_focus("missing_file.rs").unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert_eq!(bm.len(), before_len);
    assert_eq!(bm.buffer_ids(), before_ids.as_slice());
    assert_eq!(pane.active_tab, before_active);
    assert_eq!(pane.active_buffer_id(), before_active_id);
    assert_eq!(
        bm.tab_infos_for(&pane.tabs, pane.active_tab),
        before_infos
    );
    assert_buffer_manager_invariants(&bm, &pane);
}

#[test]
fn buffer_manager_close_tabs_middle_last_and_single_replacement() {
    let _lock = lock_cwd();
    let dir = TempDirGuard::new("bm_close");
    let a_path = dir.path().join("a.rs");
    let b_path = dir.path().join("b.rs");
    fs::write(&a_path, "fn a() {}").unwrap();
    fs::write(&b_path, "fn b() {}").unwrap();

    let mut bm = BufferManager::new();
    let untitled_id = bm.buffer_ids()[0];
    let mut layout = WorkspaceLayoutState::new(untitled_id);

    let a_id = bm.open_or_focus(&a_path).unwrap();
    layout.active_pane_mut().open_or_focus_tab(a_id);
    let b_id = bm.open_or_focus(&b_path).unwrap();
    layout.active_pane_mut().open_or_focus_tab(b_id);
    assert_eq!(bm.len(), 3);
    assert_eq!(layout.active_pane().active_tab, 2);

    // Out-of-range close_tab returns None without mutating state.
    assert_eq!(layout.active_pane_mut().close_tab(3), None);
    assert_eq!(bm.len(), 3);

    // Close middle tab (index 1 = a.rs) while active is 2 (b.rs): active shifts left to 1.
    let removed_mid = layout
        .active_pane_mut()
        .close_tab(1)
        .expect("close middle tab");
    assert_eq!(removed_mid, a_id);
    assert!(!layout.is_buffer_open_anywhere(a_id));
    let closed_a_doc = bm.close_buffer(a_id).expect("close a.rs from BufferManager");
    assert_eq!(closed_a_doc.path(), Some(a_path.as_path()));
    assert_eq!(layout.active_pane().active_tab, 1);
    assert_eq!(layout.active_buffer_id(), b_id);
    assert_eq!(bm.len(), 2);
    assert_buffer_manager_invariants(&bm, layout.active_pane());

    // Close active last tab (index 1 = b.rs): active clamps to 0 (untitled).
    let close_last = layout.close_tab_in_active_pane(&mut bm);
    assert_eq!(close_last.closed_buffer_id, b_id);
    assert!(!close_last.still_open_elsewhere);
    assert!(!close_last.replaced_with_untitled);
    assert_eq!(
        close_last.closed_doc.as_ref().and_then(|d| d.path()),
        Some(b_path.as_path())
    );
    assert_eq!(layout.active_pane().active_tab, 0);
    assert_eq!(layout.active_buffer_id(), untitled_id);
    assert_eq!(bm.len(), 1);
    assert_buffer_manager_invariants(&bm, layout.active_pane());

    // Edit the single remaining tab, then close it: replaced with a fresh clean untitled buffer.
    bm.get_mut(untitled_id).unwrap().insert_str("unsaved draft");
    assert!(bm.get(untitled_id).unwrap().is_dirty());
    let close_single = layout.close_tab_in_active_pane(&mut bm);
    assert_eq!(close_single.closed_buffer_id, untitled_id);
    assert!(!close_single.still_open_elsewhere);
    assert!(close_single.replaced_with_untitled);
    assert!(close_single.closed_doc.is_some());
    let new_id = layout.active_buffer_id();
    assert_ne!(new_id, untitled_id);
    assert!(!bm.contains(untitled_id));
    assert_eq!(bm.len(), 1);
    let new_doc = bm.get(new_id).unwrap();
    assert!(new_doc.is_empty());
    assert!(!new_doc.is_dirty());
    assert_eq!(new_doc.file_name(), "untitled");
    assert_buffer_manager_invariants(&bm, layout.active_pane());
}

#[test]
fn buffer_manager_dirty_flags_and_cursor_preferred_col_per_tab() {
    let _lock = lock_cwd();
    let dir = TempDirGuard::new("bm_dirty_cursor");
    let path1 = dir.path().join("one.txt");
    let path2 = dir.path().join("two.txt");
    let save_as_path = dir.path().join("three.txt");
    fs::write(&path1, "0123456789\nab\n0123456789").unwrap();
    fs::write(&path2, "alpha\nbeta").unwrap();

    let mut bm = BufferManager::from_document(Document::open_file(&path1).unwrap());
    let id0 = bm.buffer_ids()[0];
    let id1 = bm.open_or_focus(&path2).unwrap();
    let id2 = bm.new_untitled();

    let mut pane = PaneState::new(0, id0);
    pane.open_or_focus_tab(id1);
    pane.open_or_focus_tab(id2);

    // Tab 0 boundary no-ops keep is_dirty == false.
    assert!(pane.switch_to(0));
    {
        let doc0 = bm.get_mut(pane.active_buffer_id()).unwrap();
        doc0.insert_str("");
        doc0.backspace();
        doc0.set_cursor_line_col(2, 10);
        doc0.delete();
        assert!(!doc0.is_dirty());

        // Set cursor & preferred_col on tab 0: move from (0, 7) down to (1, 2).
        doc0.set_cursor_line_col(0, 7);
        doc0.move_down();
        assert_eq!(doc0.line_col(), (1, 2));
    }

    // Switch to tab 1, edit it (sets dirty on tab 1 only), position cursor at (1, 3).
    assert!(pane.switch_to(1));
    {
        let doc1 = bm.get_mut(pane.active_buffer_id()).unwrap();
        assert!(!doc1.is_dirty());
        doc1.set_cursor_line_col(1, 2);
        doc1.insert_str("X");
        assert!(doc1.is_dirty());
        assert_eq!(doc1.line_col(), (1, 3));
    }
    assert!(!bm.get(id0).unwrap().is_dirty());
    assert!(!bm.get(id2).unwrap().is_dirty());

    // Switch to tab 2 (untitled), edit & save_file_as clears dirty only on tab 2.
    assert!(pane.switch_to(2));
    {
        let doc2 = bm.get_mut(pane.active_buffer_id()).unwrap();
        doc2.insert_str("new doc");
        assert!(doc2.is_dirty());
        doc2.save_file_as(&save_as_path).unwrap();
        assert!(!doc2.is_dirty());
    }
    assert_eq!(fs::read_to_string(&save_as_path).unwrap(), "new doc");
    assert!(bm.get(id1).unwrap().is_dirty());

    // Switch back to tab 0: cursor (1, 2) and preferred_col (7) are preserved!
    assert!(pane.switch_to(0));
    {
        let doc0 = bm.get_mut(pane.active_buffer_id()).unwrap();
        assert_eq!(doc0.line_col(), (1, 2));
        doc0.move_down();
        assert_eq!(doc0.line_col(), (2, 7));

        // Edit tab 0 -> dirty == true, then save_file -> dirty == false.
        doc0.insert_str("!");
        assert!(doc0.is_dirty());
    }
    let infos = bm.tab_infos_for(&pane.tabs, pane.active_tab);
    assert!(infos[0].is_dirty);
    assert!(infos[1].is_dirty);
    assert!(!infos[2].is_dirty);

    bm.get_mut(id0).unwrap().save_file().unwrap();
    assert!(!bm.get(id0).unwrap().is_dirty());
    assert!(bm.get(id1).unwrap().is_dirty());

    // Switch back to tab 1: cursor (1, 3) is preserved.
    assert!(pane.switch_to(1));
    {
        let doc1 = bm.get_mut(pane.active_buffer_id()).unwrap();
        assert_eq!(doc1.line_col(), (1, 3));
        doc1.save_file().unwrap();
        assert!(!doc1.is_dirty());
    }
    assert_eq!(fs::read_to_string(&path2).unwrap(), "alpha\nbeXta");
}

#[test]
fn search_state_empty_zero_matches_and_clear() {
    let rope = Rope::from_str("Hello Lumen\nSearch test");
    let mut search = SearchState::new();

    assert_eq!(search.query(), "");
    assert!(search.matches().is_empty());
    assert_eq!(search.active_index(), None);
    assert_eq!(search.active_match(), None);
    assert_eq!(search.match_count(), 0);
    assert_eq!(search.counter_label(), "0/0");

    search.set_query("lumen", &rope);
    assert_eq!(search.match_count(), 1);
    assert_eq!(search.counter_label(), "1/1");

    // Empty query clears matches and sets active_index = None.
    search.set_query("", &rope);
    assert_eq!(search.query(), "");
    assert!(search.matches().is_empty());
    assert_eq!(search.active_index(), None);
    assert_eq!(search.active_match(), None);
    assert_eq!(search.counter_label(), "0/0");
    assert_eq!(search.next_match(), None);
    assert_eq!(search.prev_match(), None);
    assert_eq!(search.select_at_or_after(0), None);

    // Zero matches behavior.
    search.set_query("missing", &rope);
    assert_eq!(search.query(), "missing");
    assert!(search.matches().is_empty());
    assert_eq!(search.active_index(), None);
    assert_eq!(search.active_match(), None);
    assert_eq!(search.counter_label(), "0/0");
    assert_eq!(search.next_match(), None);
    assert_eq!(search.prev_match(), None);
    assert_eq!(search.select_at_or_after(5), None);

    // Empty rope with non-empty query.
    let empty_rope = Rope::new();
    search.set_query("a", &empty_rope);
    assert_eq!(search.match_count(), 0);
    assert_eq!(search.counter_label(), "0/0");

    // clear() resets query and state.
    search.set_query("hello", &rope);
    assert_eq!(search.match_count(), 1);
    search.clear();
    assert_eq!(search.query(), "");
    assert_eq!(search.match_count(), 0);
    assert_eq!(search.active_index(), None);
    assert_eq!(search.counter_label(), "0/0");
}

#[test]
fn search_state_ascii_non_overlapping_wrapping_and_select_at_or_after() {
    // Non-overlapping left-to-right rule: "aa" in "aaaaa" yields 2 matches at 0..2 and 2..4.
    let overlap_rope = Rope::from_str("aaaaa\nAaA");
    let mut search = SearchState::new();
    search.set_query("aa", &overlap_rope);
    let expected = [(0, 2, 0, 0, 2), (2, 4, 0, 2, 4), (6, 8, 1, 0, 2)];
    let actual: Vec<_> = search.matches().iter().map(|m| m.as_tuple()).collect();
    assert_eq!(actual, expected);

    // 14 matches across lines to verify counter_label ("2/14") and wrap-around.
    let mut text = String::new();
    for i in 0..14 {
        text.push_str(&format!("item_{i}: FoO\r\n"));
    }
    let rope = Rope::from_str(&text);
    search.set_query("foo", &rope);
    assert_eq!(search.match_count(), 14);
    assert_eq!(search.active_index(), Some(0));
    assert_eq!(search.counter_label(), "1/14");

    let second = search.next_match().unwrap();
    assert_eq!(second.line, 1);
    assert_eq!(search.active_index(), Some(1));
    assert_eq!(search.counter_label(), "2/14");

    // Advance to last match (index 13), then wrap forward to 0.
    for _ in 2..14 {
        search.next_match();
    }
    assert_eq!(search.active_index(), Some(13));
    assert_eq!(search.counter_label(), "14/14");

    let wrapped_fwd = search.next_match().unwrap();
    assert_eq!(wrapped_fwd, search.matches()[0]);
    assert_eq!(search.active_index(), Some(0));
    assert_eq!(search.counter_label(), "1/14");

    // Wrap backward from 0 to 13.
    let wrapped_bwd = search.prev_match().unwrap();
    assert_eq!(wrapped_bwd, search.matches()[13]);
    assert_eq!(search.active_index(), Some(13));
    assert_eq!(search.counter_label(), "14/14");
    assert_eq!(search.prev_match().unwrap(), search.matches()[12]);
    assert_eq!(search.counter_label(), "13/14");

    // select_at_or_after picks nearest match at or after cursor and wraps past end.
    let m0_start = search.matches()[0].char_start;
    let m5_start = search.matches()[5].char_start;
    let m13_start = search.matches()[13].char_start;

    assert_eq!(search.select_at_or_after(0), Some(search.matches()[0]));
    assert_eq!(
        search.select_at_or_after(m0_start),
        Some(search.matches()[0])
    );
    assert_eq!(
        search.select_at_or_after(m0_start + 1),
        Some(search.matches()[1])
    );
    assert_eq!(
        search.select_at_or_after(m5_start),
        Some(search.matches()[5])
    );
    assert_eq!(
        search.select_at_or_after(m13_start),
        Some(search.matches()[13])
    );
    assert_eq!(
        search.select_at_or_after(m13_start + 1),
        Some(search.matches()[0])
    );
    assert_eq!(search.active_index(), Some(0));
}

#[test]
fn search_state_utf8_multibyte_and_case_folding_expansion() {
    let text = "aé中🦀CAFÉ İstanbul İ end\n🦀中é ASCII i I";
    let rope = Rope::from_str(text);
    let mut search = SearchState::new();

    struct Case<'a> {
        query: &'a str,
        expected_slices: &'a [&'a str],
        expected_coords: &'a [(usize, usize, usize)], // (line, col_start, col_end)
    }

    let cases = [
        Case {
            query: "café",
            expected_slices: &["CAFÉ"],
            expected_coords: &[(0, 4, 8)],
        },
        Case {
            query: "🦀",
            expected_slices: &["🦀", "🦀"],
            expected_coords: &[(0, 3, 4), (1, 0, 1)],
        },
        Case {
            query: "中",
            expected_slices: &["中", "中"],
            expected_coords: &[(0, 2, 3), (1, 1, 2)],
        },
        Case {
            query: "é中",
            expected_slices: &["é中"],
            expected_coords: &[(0, 1, 3)],
        },
        Case {
            query: "İSTANBUL",
            expected_slices: &["İstanbul"],
            expected_coords: &[(0, 9, 17)],
        },
        Case {
            query: "istanbul",
            expected_slices: &[],
            expected_coords: &[],
        },
        Case {
            query: "İ",
            expected_slices: &["İ", "İ"],
            expected_coords: &[(0, 9, 10), (0, 18, 19)],
        },
        // "i" must NOT match mid-expansion inside 'İ' ("i\u{0307}") on line 0;
        // it must match only the real 'i' and 'I' on line 1 (plus 'I' in "ASCII").
        Case {
            query: "i",
            expected_slices: &["I", "I", "i", "I"],
            expected_coords: &[(1, 7, 8), (1, 8, 9), (1, 10, 11), (1, 12, 13)],
        },
        // Combining dot alone must NOT match mid-expansion of 'İ'.
        Case {
            query: "\u{0307}",
            expected_slices: &[],
            expected_coords: &[],
        },
    ];

    for case in cases {
        search.set_query(case.query, &rope);
        let matches = search.matches();
        assert_eq!(
            matches.len(),
            case.expected_slices.len(),
            "match count mismatch for query {:?}",
            case.query
        );
        for (idx, m) in matches.iter().enumerate() {
            let sliced = rope.slice(m.char_start..m.char_end).to_string();
            assert_eq!(sliced, case.expected_slices[idx], "query {:?}", case.query);
            assert_eq!(
                (m.line, m.col_start, m.col_end),
                case.expected_coords[idx],
                "coords mismatch for query {:?}",
                case.query
            );
            let line_start = rope.line_to_char(m.line);
            assert_eq!(m.char_start, line_start + m.col_start);
            assert_eq!(m.char_end, line_start + m.col_end);
        }
    }
}

#[test]
fn search_state_multiline_query_fallback() {
    let rope = Rope::from_str("first\nCAFÉ\n🦀line\ncafé\n🦀LINE");
    let mut search = SearchState::new();

    search.set_query("café\n🦀", &rope);
    assert_eq!(search.match_count(), 2);
    assert_eq!(search.counter_label(), "1/2");

    let m0: MatchSpan = search.matches()[0];
    assert_eq!(rope.slice(m0.char_start..m0.char_end).to_string(), "CAFÉ\n🦀");
    assert_eq!(m0.line, 1);
    assert_eq!(m0.col_start, 0);
    // Clamped to end of starting line when match spans a line boundary.
    assert_eq!(m0.col_end, rope.line_to_char(2) - rope.line_to_char(1));

    let m1: MatchSpan = search.matches()[1];
    assert_eq!(rope.slice(m1.char_start..m1.char_end).to_string(), "café\n🦀");
    assert_eq!(m1.line, 3);
    assert_eq!(m1.col_start, 0);
    assert_eq!(m1.col_end, rope.line_to_char(4) - rope.line_to_char(3));
}

#[test]
fn detect_git_branch_standard_slashed_nested_file_and_relative() {
    let dir = TempDirGuard::new("git_std");
    let repo = dir.path().join("repo");
    let nested = repo.join("crates/lumen-core/src");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();

    let file_in_nested = nested.join("lib.rs");
    fs::write(&file_in_nested, "pub fn x() {}\n").unwrap();
    let nonexistent_in_nested = nested.join("future/module.rs");

    // Standard branch ref.
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(detect_git_branch(&repo), Some("main".to_string()));
    assert_eq!(detect_git_branch(&nested), Some("main".to_string()));
    assert_eq!(detect_git_branch(&file_in_nested), Some("main".to_string()));
    assert_eq!(
        detect_git_branch(&nonexistent_in_nested),
        Some("main".to_string())
    );

    // Slashed branch name with CRLF.
    fs::write(
        repo.join(".git/HEAD"),
        "ref: refs/heads/feat/milestone-4\r\n",
    )
    .unwrap();
    assert_eq!(
        detect_git_branch(&file_in_nested),
        Some("feat/milestone-4".to_string())
    );

    // Relative path resolution from inside nested subdir.
    let _cwd = CwdGuard::enter(&nested);
    assert_eq!(
        detect_git_branch(Path::new(".")),
        Some("feat/milestone-4".to_string())
    );
    assert_eq!(
        detect_git_branch(Path::new("lib.rs")),
        Some("feat/milestone-4".to_string())
    );
    assert_eq!(
        detect_git_branch(Path::new("../tests/nonexistent.rs")),
        Some("feat/milestone-4".to_string())
    );
}

#[test]
fn detect_git_branch_detached_head_and_gitdir_worktree_files() {
    let _lock = lock_cwd();
    let dir = TempDirGuard::new("git_wt");

    // Detached HEAD 40-char SHA (lowercase & uppercase).
    let detached = dir.path().join("detached");
    fs::create_dir_all(detached.join(".git")).unwrap();
    fs::write(
        detached.join(".git/HEAD"),
        "abcdef1234567890abcdef1234567890abcdef12\n",
    )
    .unwrap();
    assert_eq!(detect_git_branch(&detached), Some("abcdef1".to_string()));

    fs::write(
        detached.join(".git/HEAD"),
        "FEDCBA9876543210FEDCBA9876543210FEDCBA98\n",
    )
    .unwrap();
    assert_eq!(detect_git_branch(&detached), Some("FEDCBA9".to_string()));

    // Worktree `.git` file with relative `gitdir:`.
    let wt_rel = dir.path().join("wt_rel");
    let wt_rel_sub = wt_rel.join("src");
    let actual_rel = dir.path().join("gitdirs/wt_rel");
    fs::create_dir_all(&wt_rel_sub).unwrap();
    fs::create_dir_all(&actual_rel).unwrap();
    fs::write(wt_rel.join(".git"), "gitdir: ../gitdirs/wt_rel\n").unwrap();
    fs::write(actual_rel.join("HEAD"), "ref: refs/heads/wt-rel-branch\n").unwrap();
    assert_eq!(
        detect_git_branch(&wt_rel_sub),
        Some("wt-rel-branch".to_string())
    );

    // Worktree `.git` file with absolute `gitdir:`.
    let wt_abs = dir.path().join("wt_abs");
    let actual_abs = dir.path().join("gitdirs/wt_abs");
    fs::create_dir_all(&wt_abs).unwrap();
    fs::create_dir_all(&actual_abs).unwrap();
    fs::write(
        wt_abs.join(".git"),
        format!("gitdir: {}\n", actual_abs.display()),
    )
    .unwrap();
    fs::write(
        actual_abs.join("HEAD"),
        "0123456789abcdef0123456789abcdef01234567\n",
    )
    .unwrap();
    assert_eq!(detect_git_branch(&wt_abs), Some("0123456".to_string()));
}

#[test]
fn detect_git_branch_missing_empty_corrupt_and_broken_git_boundary() {
    let _lock = lock_cwd();
    let dir = TempDirGuard::new("git_invalid");

    // Plain directory with no .git (if temp_dir itself isn't inside a git repo).
    let no_git = dir.path().join("no_git/deep");
    fs::create_dir_all(&no_git).unwrap();
    if detect_git_branch(&std::env::temp_dir()).is_none() {
        assert_eq!(detect_git_branch(&no_git), None);
    }

    // Outer valid repo enclosing an inner directory with a broken `.git`:
    // must stop at the inner `.git` and return None instead of climbing to outer repo.
    let outer = dir.path().join("outer");
    fs::create_dir_all(outer.join(".git")).unwrap();
    fs::write(outer.join(".git/HEAD"), "ref: refs/heads/outer-main\n").unwrap();
    assert_eq!(detect_git_branch(&outer), Some("outer-main".to_string()));

    // 1. Broken inner `.git` directory missing `HEAD`.
    let inner_missing_head = outer.join("inner_missing_head");
    fs::create_dir_all(inner_missing_head.join(".git")).unwrap();
    assert_eq!(detect_git_branch(&inner_missing_head), None);

    // 2. Broken inner `.git` file without valid `gitdir:`.
    let inner_bad_file = outer.join("inner_bad_file");
    fs::create_dir_all(&inner_bad_file).unwrap();
    fs::write(inner_bad_file.join(".git"), "corrupt pointer\n").unwrap();
    assert_eq!(detect_git_branch(&inner_bad_file), None);

    // 3. Invalid / empty / unrecognized HEAD contents.
    let inner_bad_head = outer.join("inner_bad_head");
    fs::create_dir_all(inner_bad_head.join(".git")).unwrap();
    for bad_head in [
        "",
        "   \n\t ",
        "ref: refs/heads/\n",
        "ref: refs/tags/v1.0.0\n",
        "not-a-valid-sha",
        "abcdef", // < 7 chars
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
    ] {
        fs::write(inner_bad_head.join(".git/HEAD"), bad_head).unwrap();
        assert_eq!(
            detect_git_branch(&inner_bad_head),
            None,
            "expected None for HEAD={bad_head:?}"
        );
    }
}
