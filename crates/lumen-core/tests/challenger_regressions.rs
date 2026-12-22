use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use lumen_core::{
    BufferManager, Document, PaneState, SearchState, WorkspaceLayoutState, detect_git_branch,
};
use ropey::Rope;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_challenger_{prefix}_{}_{id}",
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
fn insert_cr_before_lf_never_leaves_cursor_between_crlf() {
    let mut doc = Document::from_text("a\nb");
    doc.set_cursor_line_col(0, 1); // immediately before '\n'
    doc.insert_str("\r");

    let cursor = doc.cursor_char();
    let total = doc.len_chars();
    if cursor > 0 && cursor < total {
        assert!(
            !(doc.rope().char(cursor - 1) == '\r' && doc.rope().char(cursor) == '\n'),
            "cursor {cursor} landed between '\\r' and '\\n' in {:?}",
            doc.text()
        );
    }

    let (line, col) = doc.line_col();
    assert!(
        col <= doc.line_len_chars(line),
        "line_col() = ({line}, {col}) exceeds line_len_chars({line}) = {}",
        doc.line_len_chars(line)
    );
}

#[test]
fn search_state_unicode_case_folding_line_breaks_and_active_shrink() {
    // Case folding: 'İ' -> "i\u{0307}", 'ẞ' -> 'ß', 'K' -> 'k', 'Ω' -> 'ω', 'ǅ' -> 'ǆ'
    // Plus CRLF, U+2028, U+2029, and ligature 'ﬀ'.
    let text = "İ\r\nß ẞ K k Ω ω ǅ ǆ ﬀ\u{2028}match_one\u{2029}MATCH_TWO";
    let rope = Rope::from_str(text);
    let mut search = SearchState::new();

    // 'İ' must not match "i" or "\u{0307}" alone, but matches "İ".
    search.set_query("i", &rope);
    assert_eq!(search.match_count(), 0);
    search.set_query("\u{0307}", &rope);
    assert_eq!(search.match_count(), 0);
    search.set_query("İ", &rope);
    assert_eq!(search.match_count(), 1);
    assert_eq!(
        rope.slice(search.matches()[0].char_start..search.matches()[0].char_end)
            .to_string(),
        "İ"
    );

    // 'ẞ' and 'ß' fold together via c.to_lowercase().
    search.set_query("ẞ", &rope);
    assert_eq!(search.match_count(), 2);
    for m in search.matches() {
        let s = rope.slice(m.char_start..m.char_end).to_string();
        assert!(s == "ß" || s == "ẞ", "unexpected slice {s:?}");
    }

    // Kelvin sign 'K' folds to ASCII 'k' even when query is ASCII "k".
    search.set_query("k", &rope);
    assert_eq!(search.match_count(), 2);
    assert_eq!(
        rope.slice(search.matches()[0].char_start..search.matches()[0].char_end)
            .to_string(),
        "K"
    );
    assert_eq!(
        rope.slice(search.matches()[1].char_start..search.matches()[1].char_end)
            .to_string(),
        "k"
    );

    // Ohm sign 'Ω' folds to 'ω'.
    search.set_query("Ω", &rope);
    assert_eq!(search.match_count(), 2);

    // Titlecase 'ǅ' folds to 'ǆ'.
    search.set_query("Ǆ", &rope);
    assert_eq!(search.match_count(), 2);

    // Lines split by CRLF, U+2028, and U+2029 preserve exact line/col coords.
    search.set_query("match_", &rope);
    assert_eq!(search.match_count(), 2);
    assert_eq!(search.matches()[0].line, 2);
    assert_eq!(search.matches()[0].col_start, 0);
    assert_eq!(search.matches()[0].col_end, 6);
    assert_eq!(search.matches()[1].line, 3);
    assert_eq!(search.matches()[1].col_start, 0);
    assert_eq!(search.matches()[1].col_end, 6);

    // Active index clamping when buffer edits shrink matches from 8 -> 2 -> 0.
    let mut doc = Document::from_text("tok tok tok tok tok tok tok tok");
    search.set_query("tok", doc.rope());
    assert_eq!(search.match_count(), 8);
    for _ in 0..5 {
        search.next_match();
    }
    assert_eq!(search.active_index(), Some(5));
    assert_eq!(search.counter_label(), "6/8");

    let shrunk_rope = Rope::from_str("tok tok");
    search.update_matches(&shrunk_rope);
    assert_eq!(search.match_count(), 2);
    assert_eq!(search.active_index(), Some(0));
    assert_eq!(search.counter_label(), "1/2");

    doc = Document::from_text("nothing here");
    search.update_matches(doc.rope());
    assert_eq!(search.match_count(), 0);
    assert_eq!(search.active_index(), None);
    assert_eq!(search.counter_label(), "0/0");
}

#[test]
fn search_state_50k_lines_and_long_line_latency() {
    let mut big = String::with_capacity(50_000 * 36);
    for i in 0..50_000 {
        if i % 1000 == 0 {
            big.push_str(&format!("fn target_line_{i}() {{ let needle = 1; }}\n"));
        } else {
            big.push_str(&format!("fn regular_line_{i}() {{ let value = {i}; }}\n"));
        }
    }
    let rope = Rope::from_str(&big);
    let mut search = SearchState::new();

    let max_ms: u128 = if cfg!(debug_assertions) { 5_000 } else { 500 };

    let start = Instant::now();
    search.set_query("needle", &rope);
    let elapsed_ascii = start.elapsed();
    assert_eq!(search.match_count(), 50);
    assert!(
        elapsed_ascii.as_millis() < max_ms,
        "50k-line ASCII search took too long: {elapsed_ascii:?}"
    );

    // Repeated query on same rope remains fast and deterministic.
    let start_repeat = Instant::now();
    search.update_matches(&rope);
    let elapsed_repeat = start_repeat.elapsed();
    assert_eq!(search.match_count(), 50);
    assert!(
        elapsed_repeat.as_millis() < max_ms,
        "50k-line repeated search took too long: {elapsed_repeat:?}"
    );

    // Very long single line (100k chars, non-ASCII mix).
    let mut long_line = "café_".repeat(20_000);
    long_line.push_str("NEEDLE_END");
    let long_rope = Rope::from_str(&long_line);
    let start_long = Instant::now();
    search.set_query("needle_end", &long_rope);
    let elapsed_long = start_long.elapsed();
    assert_eq!(search.match_count(), 1);
    assert_eq!(
        long_rope
            .slice(search.matches()[0].char_start..search.matches()[0].char_end)
            .to_string(),
        "NEEDLE_END"
    );
    assert!(
        elapsed_long.as_millis() < max_ms,
        "100k-char long line Unicode search took too long: {elapsed_long:?}"
    );
}

#[test]
fn buffer_manager_close_indices_symlinks_and_error_bounds() {
    let dir = TempDirGuard::new("bm_edge");
    let real_a = dir.path().join("real_a.rs");
    let real_b = dir.path().join("real_b.rs");
    let missing = dir.path().join("does_not_exist.rs");
    fs::write(&real_a, "fn a() {}\n").unwrap();
    fs::write(&real_b, "fn b() {}\n").unwrap();

    #[cfg(unix)]
    let link_a = {
        let link = dir.path().join("link_a.rs");
        std::os::unix::fs::symlink(&real_a, &link).unwrap();
        link
    };

    let mut bm = BufferManager::new();
    let untitled_id = bm.buffer_ids()[0];
    let id_a = bm.open_or_focus(&real_a).unwrap();
    let id_b = bm.open_or_focus(&real_b).unwrap();

    let mut pane = PaneState::new(0, untitled_id);
    pane.open_or_focus_tab(id_a);
    pane.open_or_focus_tab(id_b);
    assert_eq!(bm.len(), 3);
    assert_eq!(pane.active_tab, 2);

    // Symlink deduplicates to real_a buffer & tab (index 1).
    #[cfg(unix)]
    {
        let (id, already) = bm.open_or_focus_with_status(&link_a).unwrap();
        assert!(already);
        assert_eq!(id, id_a);
        pane.open_or_focus_tab(id);
        assert_eq!(pane.active_tab, 1);
        assert_eq!(bm.len(), 3);
    }

    // Closing tab 0 when active is tab 2: active shifts from 2 -> 1, preserving tab 2's BufferId.
    assert!(pane.switch_to(2));
    assert_eq!(pane.active_buffer_id(), id_b);
    assert_eq!(pane.close_tab(0), Some(untitled_id));
    bm.close_buffer(untitled_id);
    assert_eq!(pane.active_tab, 1);
    assert_eq!(pane.active_buffer_id(), id_b);

    // Add a 3rd tab so we have [real_a (0), real_b (1), untitled (2)], switch to 1, close 2.
    let id_untitled2 = bm.new_untitled();
    pane.open_or_focus_tab(id_untitled2);
    assert!(pane.switch_to(1));
    assert_eq!(pane.active_buffer_id(), id_b);
    assert_eq!(pane.close_tab(2), Some(id_untitled2));
    bm.close_buffer(id_untitled2);
    assert_eq!(pane.active_tab, 1);
    assert_eq!(pane.active_buffer_id(), id_b);

    // switch_to(usize::MAX) returns false without altering active_tab.
    assert!(!pane.switch_to(usize::MAX));
    assert_eq!(pane.active_tab, 1);

    // open_or_focus on nonexistent file and on directory leaves state untouched.
    assert_eq!(
        bm.open_or_focus(&missing).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(bm.open_or_focus(dir.path()).is_err());
    assert_eq!(bm.len(), 2);
    assert_eq!(pane.active_tab, 1);

    // Close down to last remaining dirty tab -> fresh clean untitled.
    let mut layout = WorkspaceLayoutState::Single(pane);
    assert_eq!(layout.active_pane_mut().close_tab(0), Some(id_a));
    bm.close_buffer(id_a);
    assert_eq!(bm.len(), 1);
    bm.get_mut(id_b).unwrap().insert_str("dirty content");
    assert!(bm.get(id_b).unwrap().is_dirty());

    let last = layout.close_tab_in_active_pane(&mut bm);
    assert!(last.replaced_with_untitled);
    assert!(!last.still_open_elsewhere);
    assert_eq!(last.closed_buffer_id, id_b);
    let new_id = layout.active_buffer_id();
    assert_ne!(new_id, id_b);
    let new_doc = bm.get(new_id).unwrap();
    assert!(!new_doc.is_dirty());
    assert!(new_doc.is_empty());
    assert_eq!(new_doc.file_name(), "untitled");
}

#[test]
fn detect_git_branch_gitdir_nonexistent_non_utf8_and_symlinks() {
    let dir = TempDirGuard::new("git_edge");

    // 1. .git file pointing to relative nonexistent path returns None and does not climb.
    let outer = dir.path().join("outer");
    fs::create_dir_all(outer.join(".git")).unwrap();
    fs::write(outer.join(".git/HEAD"), "ref: refs/heads/outer\n").unwrap();

    let broken_wt = outer.join("broken_wt");
    fs::create_dir_all(&broken_wt).unwrap();
    fs::write(broken_wt.join(".git"), "gitdir: ./nonexistent_gitdir\n").unwrap();
    assert_eq!(detect_git_branch(&broken_wt), None);

    // 2. Non-UTF8 HEAD returns None without panic.
    let non_utf8_head = outer.join("non_utf8_head");
    fs::create_dir_all(non_utf8_head.join(".git")).unwrap();
    fs::write(non_utf8_head.join(".git/HEAD"), [0xff, 0xfe, 0xfd]).unwrap();
    assert_eq!(detect_git_branch(&non_utf8_head), None);

    // 3. Non-UTF8 .git gitdir file returns None without panic.
    let non_utf8_gitfile = outer.join("non_utf8_gitfile");
    fs::create_dir_all(&non_utf8_gitfile).unwrap();
    fs::write(non_utf8_gitfile.join(".git"), [0xff, 0xfe, 0x80]).unwrap();
    assert_eq!(detect_git_branch(&non_utf8_gitfile), None);

    // 4. Nested slash branch + CRLF + 7-char vs 6-char hex + tags ref.
    let variants = outer.join("variants");
    fs::create_dir_all(variants.join(".git")).unwrap();
    fs::write(
        variants.join(".git/HEAD"),
        "ref: refs/heads/feature/a/b\r\n",
    )
    .unwrap();
    assert_eq!(
        detect_git_branch(&variants),
        Some("feature/a/b".to_string())
    );

    fs::write(variants.join(".git/HEAD"), "ref: refs/tags/v1.0\r\n").unwrap();
    assert_eq!(detect_git_branch(&variants), None);

    fs::write(variants.join(".git/HEAD"), "abcdef\r\n").unwrap();
    assert_eq!(detect_git_branch(&variants), None);

    fs::write(variants.join(".git/HEAD"), "ABCDEF1\r\n").unwrap();
    assert_eq!(detect_git_branch(&variants), Some("ABCDEF1".to_string()));

    // 5. Symlinked .git directory and broken symlink .git.
    #[cfg(unix)]
    {
        let target_git = dir.path().join("target_git_dir");
        fs::create_dir_all(&target_git).unwrap();
        fs::write(target_git.join("HEAD"), "ref: refs/heads/symlink-branch\n").unwrap();

        let sym_repo = outer.join("sym_repo");
        fs::create_dir_all(&sym_repo).unwrap();
        std::os::unix::fs::symlink(&target_git, sym_repo.join(".git")).unwrap();
        assert_eq!(
            detect_git_branch(&sym_repo),
            Some("symlink-branch".to_string())
        );

        let broken_sym_repo = outer.join("broken_sym_repo");
        fs::create_dir_all(&broken_sym_repo).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("missing_git_target"),
            broken_sym_repo.join(".git"),
        )
        .unwrap();
        // Broken symlink must stop walk instead of climbing to outer repo.
        assert_eq!(detect_git_branch(&broken_sym_repo), None);
    }
}
