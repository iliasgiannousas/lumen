use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use lumen_core::{
    BufferManager, Document, Language, MAX_PREVIEW_CHARS, PaneViewState, SearchOptions,
    SearchReport, SplitAxis, WorkspaceLayoutState, run_project_search,
    run_project_search_with_progress,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_m7_ch_core_{prefix}_{}_{id}",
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

fn assert_hit_invariants(hit: &lumen_core::SearchHit, line_chars: usize) {
    assert!(
        hit.col_start <= hit.col_end,
        "col_start={} > col_end={}",
        hit.col_start,
        hit.col_end
    );
    assert!(
        hit.col_end <= line_chars,
        "col_end={} > line_chars={line_chars}",
        hit.col_end
    );
    let preview = &hit.byte_line_preview;
    let char_count = preview.chars().count();
    assert!(
        char_count <= MAX_PREVIEW_CHARS,
        "preview char count {char_count} exceeded {MAX_PREVIEW_CHARS}: {preview:?}"
    );
    assert!(
        preview.len() <= MAX_PREVIEW_CHARS * 4,
        "preview byte length {} exceeded max UTF-8 bound",
        preview.len()
    );
    assert!(
        hit.preview_match_range.start <= hit.preview_match_range.end,
        "inverted preview_match_range: {:?}",
        hit.preview_match_range
    );
    assert!(
        hit.preview_match_range.end <= preview.len(),
        "preview_match_range {:?} out of bounds for len {}",
        hit.preview_match_range,
        preview.len()
    );
    assert!(
        preview.is_char_boundary(hit.preview_match_range.start),
        "preview_match_range.start {} is not a UTF-8 char boundary in {:?}",
        hit.preview_match_range.start,
        preview
    );
    assert!(
        preview.is_char_boundary(hit.preview_match_range.end),
        "preview_match_range.end {} is not a UTF-8 char boundary in {:?}",
        hit.preview_match_range.end,
        preview
    );
}

#[test]
fn project_search_long_minified_100kb_multibyte_and_giant_matches() {
    let dir = TempDirGuard::new("minified_100kb");
    let root = dir.path();

    // 1. >100KB single-line minified file with emojis, CJK, and accented UTF-8 around matches.
    let unit = "🦀日本語αβγé";
    let pad = unit.repeat(2000); // 16,000 chars (~38KB)
    let mut minified = String::new();
    minified.push_str("   ");
    minified.push_str(&pad);
    minified.push_str("NEEDLE_ONE");
    minified.push_str(&pad);
    minified.push_str("NEEDLE_TWO");
    minified.push_str(&pad);
    assert!(minified.len() > 100_000);

    let line0_chars = minified.chars().count();
    fs::write(root.join("minified.js"), &minified).unwrap();

    let report = run_project_search(
        root,
        &SearchOptions {
            query: "NEEDLE_".to_string(),
            case_sensitive: true,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(report.total_matches, 2);
    for hit in &report.groups[0].matches {
        assert_hit_invariants(hit, line0_chars);
        let matched = &hit.byte_line_preview[hit.preview_match_range.clone()];
        assert_eq!(matched, "NEEDLE_");
    }

    // 2. Single regex match around and above MAX_PREVIEW_CHARS (155, 158, 160, 161, 300 chars)
    // embedded in multibyte text at start, middle, and end of line.
    let mut giant_lines = String::new();
    for len in [155usize, 158, 160, 161, 300] {
        let m = "🦀".repeat(len);
        giant_lines.push_str(&format!("{m} tail\n"));
        giant_lines.push_str(&format!("{} {m} {}\n", "日".repeat(30), "é".repeat(30)));
        giant_lines.push_str(&format!("head {m}\n"));
    }
    fs::write(root.join("giant.txt"), &giant_lines).unwrap();
    let line_char_counts: Vec<usize> = giant_lines.lines().map(|l| l.chars().count()).collect();

    let giant_report = run_project_search(
        root,
        &SearchOptions {
            query: "🦀{100,}".to_string(),
            use_regex: true,
            max_per_file: 50,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(giant_report.total_matches, 15);
    for hit in &giant_report.groups[0].matches {
        assert_hit_invariants(hit, line_char_counts[hit.line]);
        assert!(!hit.preview_match_range.is_empty());
    }

    // 3. 100KB single line with thousands of matches: max_per_file caps cleanly without runaway time/RAM.
    let many_matches_line = "tok_🦀 ".repeat(15_000); // >100KB single line
    fs::write(root.join("many_on_one_line.txt"), &many_matches_line).unwrap();
    let t0 = Instant::now();
    let capped_line_report = run_project_search(
        root,
        &SearchOptions {
            query: "tok_🦀".to_string(),
            max_per_file: 20,
            max_total_matches: 500,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "100KB single line search took too long: {:?}",
        t0.elapsed()
    );
    let many_group = capped_line_report
        .groups
        .iter()
        .find(|g| g.relative_path == "many_on_one_line.txt")
        .unwrap();
    assert_eq!(many_group.matches.len(), 20);
    for hit in &many_group.matches {
        assert_hit_invariants(hit, many_matches_line.chars().count());
    }
}

#[test]
fn project_search_binary_null_offsets_non_utf8_symlinks_and_nested_gitignore() {
    let dir = TempDirGuard::new("bin_sym_gi");
    let root = dir.path();

    // Nested .gitignore with negation
    fs::write(root.join(".gitignore"), "*.tmp\nignored_root/\n").unwrap();
    fs::create_dir_all(root.join("sub/deep")).unwrap();
    fs::write(root.join("sub/.gitignore"), "*.log\n!keep.log\n").unwrap();
    fs::create_dir_all(root.join("ignored_root")).unwrap();
    fs::write(root.join("a.tmp"), "needle\n").unwrap();
    fs::write(root.join("ignored_root/x.txt"), "needle\n").unwrap();
    fs::write(root.join("sub/drop.log"), "needle\n").unwrap();
    fs::write(root.join("sub/keep.log"), "needle\n").unwrap();
    fs::write(root.join("sub/deep/ok.rs"), "needle\n").unwrap();

    // Binary files:
    // - NUL near start (before match)
    fs::write(root.join("bin_early.dat"), b"\x00needle\n").unwrap();
    // - NUL after byte 8192 (at byte 10_000) before match
    let mut bin_mid = vec![b'a'; 10_000];
    bin_mid.push(0);
    bin_mid.extend_from_slice(b"\nneedle\n");
    fs::write(root.join("bin_after_8k_before_match.dat"), &bin_mid).unwrap();
    // - NUL at byte 10_000 AFTER match on line 0 (within initial read buffer)
    let mut bin_after_match = b"needle\n".to_vec();
    bin_after_match.resize(10_000, b'b');
    bin_after_match.push(0);
    bin_after_match.extend_from_slice(b"\nneedle_two\n");
    fs::write(root.join("bin_after_8k_after_match.dat"), &bin_after_match).unwrap();

    // Non-UTF8 bytes before, inside, and after match (avoiding UTF-16 BOM \xff\xfe at byte 0).
    let mut non_utf8 = Vec::new();
    non_utf8.extend_from_slice(b"a \xff\xfe\xe2\x82 prefix ");
    non_utf8.extend_from_slice(b"needle");
    non_utf8.extend_from_slice(b" \xc3\x28 suffix \xff\n");
    fs::write(root.join("sub/non_utf8_edge.txt"), &non_utf8).unwrap();

    // Symlinks: cyclic symlink, broken symlink, and file symlink.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root, root.join("sub/cycle_to_root")).unwrap();
        std::os::unix::fs::symlink(root.join("does_not_exist"), root.join("sub/broken_link.rs"))
            .unwrap();
        std::os::unix::fs::symlink(root.join("sub/deep/ok.rs"), root.join("sub/link_ok.rs"))
            .unwrap();
    }

    let report = run_project_search(
        root,
        &SearchOptions {
            query: "needle".to_string(),
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();

    let rels: Vec<&str> = report
        .groups
        .iter()
        .map(|g| g.relative_path.as_str())
        .collect();
    assert!(rels.contains(&"sub/keep.log"), "rels={rels:?}");
    assert!(rels.contains(&"sub/deep/ok.rs"), "rels={rels:?}");
    assert!(rels.contains(&"sub/non_utf8_edge.txt"), "rels={rels:?}");
    assert!(!rels.contains(&"a.tmp"));
    assert!(!rels.contains(&"ignored_root/x.txt"));
    assert!(!rels.contains(&"sub/drop.log"));
    assert!(!rels.contains(&"bin_early.dat"));
    assert!(!rels.contains(&"bin_after_8k_before_match.dat"));
    assert!(!rels.contains(&"sub/broken_link.rs"));

    // Verify non-UTF8 hit invariants and exact match slice.
    let n_group = report
        .groups
        .iter()
        .find(|g| g.relative_path == "sub/non_utf8_edge.txt")
        .unwrap();
    let hit = &n_group.matches[0];
    let lossy_line = String::from_utf8_lossy(&non_utf8[..non_utf8.len() - 1]);
    assert_hit_invariants(hit, lossy_line.chars().count());
    assert_eq!(
        &hit.byte_line_preview[hit.preview_match_range.clone()],
        "needle"
    );

    // Searching a broken symlink as root returns empty report without error.
    #[cfg(unix)]
    {
        let broken_root = root.join("sub/broken_link.rs");
        let broken_rep = run_project_search(
            &broken_root,
            &SearchOptions {
                query: "needle".to_string(),
                ..SearchOptions::default()
            },
            || false,
        )
        .unwrap();
        assert_eq!(broken_rep, SearchReport::default());
    }
}

#[test]
fn project_search_invalid_regexes_zero_caps_empty_and_zero_length_matches() {
    let dir = TempDirGuard::new("regex_edge");
    fs::write(
        dir.path().join("sample.txt"),
        "alpha\nbeta [ ( * \\p{foo} (?P<unclosed\n",
    )
    .unwrap();

    for bad_regex in ["[", "(", "*", r"\p{foo}", r"\", "(?P<unclosed", "a{5,2}"] {
        let err = run_project_search(
            dir.path(),
            &SearchOptions {
                query: bad_regex.to_string(),
                use_regex: true,
                ..SearchOptions::default()
            },
            || false,
        );
        assert!(
            err.is_err(),
            "expected regex parse error for {bad_regex:?}, got {err:?}"
        );

        // Same strings with use_regex = false succeed as literals without panicking.
        let lit = run_project_search(
            dir.path(),
            &SearchOptions {
                query: bad_regex.to_string(),
                use_regex: false,
                ..SearchOptions::default()
            },
            || false,
        );
        assert!(lit.is_ok(), "literal search failed for {bad_regex:?}");
    }

    // Empty query with use_regex: true short-circuits cleanly.
    let empty_re = run_project_search(
        dir.path(),
        &SearchOptions {
            query: String::new(),
            use_regex: true,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(empty_re, SearchReport::default());

    // Zero caps with use_regex: true short-circuit cleanly.
    assert_eq!(
        run_project_search(
            dir.path(),
            &SearchOptions {
                query: "alpha".to_string(),
                use_regex: true,
                max_total_matches: 0,
                ..SearchOptions::default()
            },
            || false,
        )
        .unwrap(),
        SearchReport::default()
    );
    assert_eq!(
        run_project_search(
            dir.path(),
            &SearchOptions {
                query: "alpha".to_string(),
                use_regex: true,
                max_per_file: 0,
                ..SearchOptions::default()
            },
            || false,
        )
        .unwrap(),
        SearchReport::default()
    );

    // Zero-length regexes (`^`, `a*`) do not panic or infinite-loop, respect caps, and keep valid ranges.
    for zre in ["^", "a*"] {
        let rep = run_project_search(
            dir.path(),
            &SearchOptions {
                query: zre.to_string(),
                use_regex: true,
                max_per_file: 3,
                max_total_matches: 5,
                ..SearchOptions::default()
            },
            || false,
        )
        .unwrap();
        assert!(rep.total_matches <= 5);
        for g in &rep.groups {
            assert!(g.matches.len() <= 3);
            for hit in &g.matches {
                assert_hit_invariants(hit, 200);
            }
        }
    }
}

#[test]
fn project_search_rapid_concurrent_generation_cancellation_across_bursts() {
    let dir = TempDirGuard::new("concurrent_cancel");
    for i in 0..150 {
        let content = if i == 140 {
            "final_unique_needle_xyz\ncommon_token\n"
        } else {
            "common_token\n"
        };
        fs::write(dir.path().join(format!("f_{i:03}.txt")), content).unwrap();
    }

    let latest_gen = Arc::new(AtomicU64::new(0));
    let (req_tx, req_rx) = mpsc::channel::<(u64, String)>();
    let (ev_tx, ev_rx) = mpsc::channel::<(u64, usize, bool)>();

    let worker_gen = Arc::clone(&latest_gen);
    let root = dir.path().to_path_buf();
    let worker = thread::spawn(move || {
        while let Ok((mut gen_id, mut query)) = req_rx.recv() {
            // Short 15ms debounce so worker enters searches and gets cancelled mid-walk across bursts.
            loop {
                match req_rx.recv_timeout(Duration::from_millis(15)) {
                    Ok((ng, nq)) => {
                        gen_id = ng;
                        query = nq;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if worker_gen.load(Ordering::Acquire) != gen_id {
                continue;
            }
            let res = run_project_search_with_progress(
                &root,
                &SearchOptions {
                    query,
                    ..SearchOptions::default()
                },
                || worker_gen.load(Ordering::Acquire) != gen_id,
                |batch, done| {
                    let count: usize = batch.iter().map(|g| g.matches.len()).sum();
                    if count > 0 || done {
                        let _ = ev_tx.send((gen_id, count, done));
                    }
                },
            )
            .unwrap();
            if res.cancelled {
                // Cancelled searches must not emit done=true.
                let _ = ev_tx.send((gen_id, 0, false));
            }
        }
    });

    // Fire multiple bursts separated by ~20ms to overlap worker walks with cancellations.
    let mut final_gen = 0u64;
    for burst in 0..12u64 {
        final_gen = burst + 1;
        latest_gen.store(final_gen, Ordering::Release);
        let q = if burst == 11 {
            "final_unique_needle_xyz".to_string()
        } else {
            "common_token".to_string()
        };
        req_tx.send((final_gen, q)).unwrap();
        if burst < 11 {
            thread::sleep(Duration::from_millis(20));
        }
    }

    let mut final_matches = 0usize;
    let mut final_done = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match ev_rx.recv_timeout(Duration::from_millis(50)) {
            Ok((g, count, done)) => {
                if g == final_gen {
                    final_matches += count;
                    if done {
                        final_done = true;
                        break;
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    latest_gen.store(u64::MAX, Ordering::Release);
    drop(req_tx);
    worker.join().unwrap();

    assert!(final_done, "final generation search did not complete");
    assert_eq!(final_matches, 1);
}

#[test]
fn split_pane_last_tab_close_mixed_dirty_clean_shared_delete_crlf_and_nonfinite_ratios() {
    let mut bm = BufferManager::from_document(Document::from_text_with_language(
        "fn first() {\r\n    let x = 1;\r\n}\r\n",
        Language::Rust,
    ));
    let shared = bm.buffer_ids()[0];
    let dirty_p1 = bm.new_untitled();
    let clean_p1 = bm.new_untitled();
    bm.get_mut(dirty_p1).unwrap().insert_str("dirty p1");

    let mut layout = WorkspaceLayoutState::new(shared);
    layout.split(SplitAxis::Vertical);
    assert_eq!(layout.active_pane_index(), 1);

    // 1. Closing last tab in Pane 1 while same buffer is open in Pane 0:
    // still_open_elsewhere == true, replaced_with_untitled == true, buffer retained.
    let out = layout.close_tab_in_active_pane(&mut bm);
    assert_eq!(out.closed_buffer_id, shared);
    assert!(out.still_open_elsewhere);
    assert!(out.replaced_with_untitled);
    assert!(out.closed_doc.is_none());
    assert!(bm.contains(shared));
    let untitled_p1 = layout.pane(1).unwrap().active_buffer_id();
    assert_ne!(untitled_p1, shared);
    assert_eq!(layout.pane(1).unwrap().tabs, vec![untitled_p1]);

    // 2. Closing Pane 1 when it has dirty + clean + shared buffers:
    // shared stays in Pane 0, dirty_p1 moves to Pane 0, clean_p1 + untitled_p1 reported clean unreferenced.
    {
        let p1 = layout.pane_mut(1).unwrap();
        p1.open_or_focus_tab(shared);
        p1.open_or_focus_tab(dirty_p1);
        p1.open_or_focus_tab(clean_p1);
    }
    let clean_dropped = layout.close_active_pane(&bm);
    assert!(!layout.is_split());
    assert!(clean_dropped.contains(&clean_p1));
    assert!(clean_dropped.contains(&untitled_p1));
    assert!(!clean_dropped.contains(&shared));
    assert!(!clean_dropped.contains(&dirty_p1));
    for id in clean_dropped {
        bm.close_buffer(id);
    }
    assert!(layout.active_pane().tabs.contains(&shared));
    assert!(layout.active_pane().tabs.contains(&dirty_p1));

    // 3. Delete entire file contents in Pane 0 while Pane 1 has cursor, selection anchor, and deep scroll.
    assert!(layout.active_pane_mut().switch_to(0));
    layout.split(SplitAxis::Horizontal);
    layout.pane_mut(1).unwrap().view_states.insert(
        shared,
        PaneViewState {
            scroll_y: 450.0,
            cursor: 25,
            selection_anchor: Some(15),
            ..Default::default()
        },
    );

    {
        let doc = bm.get_mut(shared).unwrap();
        doc.select_all();
        doc.backspace();
        assert!(doc.is_empty());
        assert!(doc.is_dirty());
    }
    layout.clamp_pane_views(shared, bm.get(shared).unwrap());
    let vs1 = layout.pane(1).unwrap().view_states.get(&shared).unwrap();
    assert_eq!(vs1.cursor, 0);
    assert_eq!(vs1.selection_anchor, Some(0));

    // Restore empty doc in Pane 1 clears selection range cleanly and leaves cursor 0.
    let restored_scroll = layout
        .pane(1)
        .unwrap()
        .restore_view_state(shared, bm.get_mut(shared).unwrap());
    assert_eq!(restored_scroll, 450.0);
    assert_eq!(bm.get(shared).unwrap().cursor_char(), 0);
    assert!(!bm.get(shared).unwrap().has_selection());

    // 4. CRLF boundary clamping and restore_view_state when cursor/anchor land inside \r\n.
    assert!(bm.get_mut(shared).unwrap().undo()); // restores "fn first() {\r\n..."
    // In "fn first() {\r\n", indices 0..12 are "fn first() {", 12 is '\r', 13 is '\n'.
    // Position 13 is between '\r' and '\n'.
    layout.pane_mut(1).unwrap().view_states.insert(
        shared,
        PaneViewState {
            scroll_y: -10.0,
            cursor: 13,
            selection_anchor: Some(13),
            ..Default::default()
        },
    );
    layout.clamp_pane_views(shared, bm.get(shared).unwrap());
    let vs1_crlf = layout.pane(1).unwrap().view_states.get(&shared).unwrap();
    assert_eq!(vs1_crlf.scroll_y, 0.0);
    assert_eq!(vs1_crlf.cursor, 14);
    assert_eq!(vs1_crlf.selection_anchor, Some(14));

    // Also verify restore_view_state snaps un-clamped 13 out of CRLF on its own.
    layout.pane_mut(0).unwrap().view_states.insert(
        shared,
        PaneViewState {
            scroll_y: f32::INFINITY,
            cursor: 13,
            selection_anchor: Some(13),
            ..Default::default()
        },
    );
    let scroll0 = layout
        .pane(0)
        .unwrap()
        .restore_view_state(shared, bm.get_mut(shared).unwrap());
    assert_eq!(scroll0, 0.0);
    assert_eq!(bm.get(shared).unwrap().cursor_char(), 14);
    assert!(!bm.get(shared).unwrap().has_selection());

    // 5. Extreme/non-finite divider ratios.
    for (bad, expected) in [
        (f32::NAN, 0.5),
        (f32::INFINITY, 0.5),
        (f32::NEG_INFINITY, 0.5),
        (-1e20, 0.2),
        (1e20, 0.8),
    ] {
        layout.set_ratio(bad);
        let WorkspaceLayoutState::Split { ratio, .. } = layout else {
            unreachable!();
        };
        assert_eq!(ratio, expected);
    }
}
