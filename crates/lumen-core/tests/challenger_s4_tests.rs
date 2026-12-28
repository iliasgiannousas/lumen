use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use lumen_core::git::GitFileStatusKind;
use lumen_core::git_diff::{
    GitHeadStatus, build_hunk_patch, compute_hunks, compute_line_diff, compute_side_by_side_diff,
    fetch_git_head_content,
};
use lumen_core::git_scm::{
    GitScmError, GitTask, GitTaskResult, GitWorker, fetch_git_blame_file, fetch_git_blame_line,
    format_blame_annotation, git_discard_file, git_discard_hunk, git_list_branches,
    git_show_head_content, git_show_index_content, git_stage_file, git_stage_hunk, git_status,
    git_unstage_all, git_unstage_file, git_unstage_hunk, parse_blame_porcelain,
};
use lumen_core::merge_conflict::{
    ConflictChoice, conflict_at_line, next_conflict_line, parse_conflicts, prev_conflict_line,
    resolve_conflict, resolve_conflict_at_line,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_challenger_s4_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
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

fn git_available() -> bool {
    let mut cmd = Command::new("git");
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.status().is_ok_and(|s| s.success())
}

fn run_git(dir: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_test_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.email", "challenger@lumen.dev"]);
    run_git(dir, &["config", "user.name", "Challenger"]);
    run_git(dir, &["config", "core.autocrlf", "false"]);
}

#[test]
fn special_filenames_spaces_unicode_and_leading_dashes_guard() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("special_names");
    init_test_repo(dir.path());

    // Create a canary file in repo root that `-rf` could endanger if `--` were missing in `git rm` / `git clean`
    let canary = dir.path().join("canary.txt");
    fs::write(&canary, "must survive\n").unwrap();
    git_stage_file(dir.path(), "canary.txt").unwrap();
    run_git(dir.path(), &["commit", "-m", "canary"]);

    let special_paths = [
        "-rf",
        "--cached",
        "dir with spaces/my file.txt",
        "café 🦀/ünïcödé file.rs",
        "a b/c d.txt",
    ];

    for rel in &special_paths {
        let full = dir.path().join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, "line1\nline2\nline3\nline4\nline5\n").unwrap();
    }

    // Status should report untracked files and collapsed untracked directories cleanly
    let st_untracked = git_status(dir.path()).unwrap();
    for expected in ["-rf", "--cached", "dir with spaces/", "café 🦀/", "a b/"] {
        assert!(
            st_untracked.untracked.iter().any(|e| e.path == expected),
            "missing untracked {expected:?} in {:?}",
            st_untracked.untracked
        );
    }

    // Stage & unstage & commit each special path
    for rel in &special_paths {
        git_stage_file(dir.path(), rel).unwrap();
        let st = git_status(dir.path()).unwrap();
        assert!(
            st.staged
                .iter()
                .any(|e| e.path == *rel && e.kind == GitFileStatusKind::Added)
        );
        git_unstage_file(dir.path(), rel).unwrap();
        let st2 = git_status(dir.path()).unwrap();
        assert!(!st2.staged.iter().any(|e| e.path == *rel));
        git_stage_file(dir.path(), rel).unwrap();
    }
    run_git(dir.path(), &["commit", "-m", "add special files"]);
    assert!(canary.exists());

    // Modify, inspect HEAD/index/blame, hunk-stage, hunk-unstage, and discard each special path
    for rel in &special_paths {
        let full = dir.path().join(rel);
        fs::write(&full, "line1_mod\nline2\nline3\nline4\nline5_mod\n").unwrap();

        let head_res = fetch_git_head_content(&full);
        assert_eq!(head_res.status, GitHeadStatus::Tracked, "failed for {rel}");
        assert_eq!(head_res.relative_path.as_deref(), Some(*rel));
        assert_eq!(
            git_show_head_content(dir.path(), rel).unwrap().as_deref(),
            Some("line1\nline2\nline3\nline4\nline5\n")
        );

        let blame = fetch_git_blame_file(dir.path(), rel).unwrap();
        assert_eq!(blame.len(), 5, "blame failed for {rel}");
        assert!(blame[0].is_uncommitted);
        assert!(!blame[1].is_uncommitted);
        let blame_l2 = fetch_git_blame_line(dir.path(), rel, 2).unwrap().unwrap();
        assert_eq!(blame_l2.author, "Challenger");

        let hunks = compute_hunks(
            "line1\nline2\nline3\nline4\nline5\n",
            "line1_mod\nline2\nline3\nline4\nline5_mod\n",
            1,
        );
        assert_eq!(hunks.len(), 2);

        // Hunk stage & unstage on special filename
        git_stage_hunk(dir.path(), rel, &hunks[0]).unwrap();
        let idx = git_show_index_content(dir.path(), rel).unwrap().unwrap();
        assert!(idx.contains("line1_mod"));
        assert!(!idx.contains("line5_mod"));

        git_unstage_hunk(dir.path(), rel, &hunks[0]).unwrap();
        let idx2 = git_show_index_content(dir.path(), rel).unwrap().unwrap();
        assert!(!idx2.contains("line1_mod"));

        // Discard tracked file with `--` guard
        git_discard_file(dir.path(), rel, false).unwrap();
        assert_eq!(
            fs::read_to_string(&full).unwrap(),
            "line1\nline2\nline3\nline4\nline5\n"
        );
    }

    // Untracked `-rf` discard must NOT delete anything else
    let untracked_dash = dir.path().join("-rf-untracked");
    fs::write(&untracked_dash, "temp\n").unwrap();
    git_discard_file(dir.path(), "-rf-untracked", true).unwrap();
    assert!(!untracked_dash.exists());
    assert!(canary.exists());
}

#[test]
fn unborn_head_edge_cases() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("unborn_edge");
    init_test_repo(dir.path());

    // Empty unborn repo
    let st = git_status(dir.path()).unwrap();
    assert!(!st.has_commits);
    assert_eq!(st.branch.as_deref(), Some("main"));
    assert!(st.is_clean());
    assert!(git_list_branches(dir.path()).unwrap().is_empty());
    // Unstage all on empty unborn index should succeed without error
    git_unstage_all(dir.path()).unwrap();

    // Stage two files (one with leading dash) on unborn HEAD, then unstage all
    fs::write(dir.path().join("-dash.txt"), "hello\n").unwrap();
    fs::write(dir.path().join("space file.txt"), "world\n").unwrap();
    git_stage_file(dir.path(), "-dash.txt").unwrap();
    git_stage_file(dir.path(), "space file.txt").unwrap();

    let st2 = git_status(dir.path()).unwrap();
    assert_eq!(st2.staged.len(), 2);

    // fetch_git_head_content on staged-but-uncommitted file reports Untracked (absent from HEAD)
    let head_res = fetch_git_head_content(&dir.path().join("-dash.txt"));
    assert_eq!(head_res.status, GitHeadStatus::Untracked);
    assert!(head_res.head_text.is_none());

    // Blame on unborn HEAD errors cleanly without panic
    assert!(matches!(
        fetch_git_blame_file(dir.path(), "-dash.txt"),
        Err(GitScmError::CommandFailed { .. })
    ));

    // Unstage single file and unstage all on unborn HEAD
    git_unstage_file(dir.path(), "-dash.txt").unwrap();
    assert_eq!(git_status(dir.path()).unwrap().staged.len(), 1);
    git_unstage_all(dir.path()).unwrap();
    let st3 = git_status(dir.path()).unwrap();
    assert!(st3.staged.is_empty());
    assert_eq!(st3.untracked.len(), 2);
}

#[test]
fn partial_hunk_stage_unstage_first_last_lines_and_no_trailing_newline() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("hunk_boundaries");
    init_test_repo(dir.path());

    // Case 1: First line and last line without trailing newline (distant hunks)
    let rel = "boundary.txt";
    let mut base_lines: Vec<String> = (1..=15).map(|i| format!("row_{i}\n")).collect();
    base_lines[14] = "row_15_no_nl".to_string(); // no trailing newline!
    let base = base_lines.concat();
    fs::write(dir.path().join(rel), &base).unwrap();
    git_stage_file(dir.path(), rel).unwrap();
    run_git(dir.path(), &["commit", "-m", "base without trailing nl"]);

    let mut work_lines: Vec<String> = (1..=15).map(|i| format!("row_{i}\n")).collect();
    work_lines[0] = "row_1_first_mod\n".to_string();
    work_lines[14] = "row_15_last_mod_no_nl".to_string();
    let work = work_lines.concat();
    fs::write(dir.path().join(rel), &work).unwrap();

    let hunks = compute_hunks(&base, &work, 2);
    assert_eq!(hunks.len(), 2);
    assert_eq!(hunks[0].old_start, 1);
    assert_eq!(hunks[0].new_start, 1);

    // Stage only last-line no-newline hunk, verify index has new last line without trailing newline
    git_stage_hunk(dir.path(), rel, &hunks[1]).unwrap();
    let idx_after_last = git_show_index_content(dir.path(), rel).unwrap().unwrap();
    assert!(idx_after_last.starts_with("row_1\n"));
    assert!(idx_after_last.ends_with("row_15_last_mod_no_nl"));
    assert!(!idx_after_last.ends_with('\n'));

    // Unstage last-line no-newline hunk
    git_unstage_hunk(dir.path(), rel, &hunks[1]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), rel).unwrap().as_deref(),
        Some(base.as_str())
    );

    // Stage first-line hunk, then discard first-line hunk from working tree?
    // First test stage/unstage first-line hunk:
    git_stage_hunk(dir.path(), rel, &hunks[0]).unwrap();
    let idx_after_first = git_show_index_content(dir.path(), rel).unwrap().unwrap();
    assert!(idx_after_first.starts_with("row_1_first_mod\n"));
    assert!(idx_after_first.ends_with("row_15_no_nl"));
    git_unstage_hunk(dir.path(), rel, &hunks[0]).unwrap();

    // Discard last-line no-newline hunk from working tree
    git_discard_hunk(dir.path(), rel, &hunks[1]).unwrap();
    let work_after_discard = fs::read_to_string(dir.path().join(rel)).unwrap();
    assert!(work_after_discard.starts_with("row_1_first_mod\n"));
    assert!(work_after_discard.ends_with("row_15_no_nl"));

    // Case 2: Single-line file without trailing newline -> adding trailing newline + second line
    let single = "single.txt";
    fs::write(dir.path().join(single), "only").unwrap();
    git_stage_file(dir.path(), single).unwrap();
    run_git(dir.path(), &["commit", "-m", "single line no nl"]);

    fs::write(dir.path().join(single), "only\nadded").unwrap();
    let s_hunks = compute_hunks("only", "only\nadded", 0);
    assert_eq!(s_hunks.len(), 1);
    git_stage_hunk(dir.path(), single, &s_hunks[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), single)
            .unwrap()
            .as_deref(),
        Some("only\nadded")
    );
    git_unstage_hunk(dir.path(), single, &s_hunks[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), single)
            .unwrap()
            .as_deref(),
        Some("only")
    );

    // Case 3: Pure deletion at line 1 and pure deletion at last line
    let del_file = "deletes.txt";
    let del_base: String = (1..=12).map(|i| format!("d_{i}\n")).collect();
    fs::write(dir.path().join(del_file), &del_base).unwrap();
    git_stage_file(dir.path(), del_file).unwrap();
    run_git(dir.path(), &["commit", "-m", "deletes base"]);

    let del_work: String = (2..=11).map(|i| format!("d_{i}\n")).collect();
    fs::write(dir.path().join(del_file), &del_work).unwrap();
    let del_hunks = compute_hunks(&del_base, &del_work, 1);
    assert_eq!(del_hunks.len(), 2);
    git_stage_hunk(dir.path(), del_file, &del_hunks[0]).unwrap();
    let idx_del = git_show_index_content(dir.path(), del_file)
        .unwrap()
        .unwrap();
    assert!(idx_del.starts_with("d_2\n"));
    assert!(idx_del.ends_with("d_12\n"));
    git_unstage_hunk(dir.path(), del_file, &del_hunks[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), del_file)
            .unwrap()
            .as_deref(),
        Some(del_base.as_str())
    );
}

#[test]
fn crlf_hunk_patch_check_and_line_diff_parity() {
    // Line diff markers normalize CRLF cleanly
    let crlf_old = "a\r\nb\r\nc\r\nd\r\n";
    let crlf_new = "a\r\nb_mod\r\nc\r\nd\r\n";
    let markers = compute_line_diff(crlf_old, crlf_new);
    assert_eq!(markers.modified_count, 1);
    assert_eq!(markers.added_count, 0);

    // Note: compute_hunks normalizes CRLF -> LF, so verify whether git_stage_hunk on a CRLF file
    // succeeds or returns a clean error (never panics). Let's probe actual git behavior!
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("crlf_hunk");
    init_test_repo(dir.path());
    let rel = "crlf.txt";
    fs::write(dir.path().join(rel), crlf_old).unwrap();
    git_stage_file(dir.path(), rel).unwrap();
    run_git(dir.path(), &["commit", "-m", "crlf base"]);
    fs::write(dir.path().join(rel), crlf_new).unwrap();

    let hunks = compute_hunks(crlf_old, crlf_new, 3);
    assert_eq!(hunks.len(), 1);
    let patch = build_hunk_patch(rel, &hunks[0]);
    assert!(patch.contains("-b\n+b_mod\n"));
    // Probe: does git_stage_hunk apply cleanly on a CRLF blob in git?
    let res = git_stage_hunk(dir.path(), rel, &hunks[0]);
    assert!(
        res.is_ok(),
        "BUG: git_stage_hunk failed on CRLF file: {res:?}"
    );
}

#[test]
fn concurrent_git_worker_bursts_and_error_resilience() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("worker_burst");
    init_test_repo(dir.path());
    fs::write(dir.path().join("main.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    git_stage_file(dir.path(), "main.rs").unwrap();
    run_git(dir.path(), &["commit", "-m", "init"]);

    let non_git = TempDirGuard::new("non_git_dir");

    let worker = GitWorker::new();
    let (tx, rx) = mpsc::channel();
    let mut expected_ids = Vec::new();

    // Burst 48 concurrent submissions across 4 threads (mix of valid status/blame/branches and NotGitRepo errors)
    thread::scope(|s| {
        for t in 0..4 {
            let worker_ref = &worker;
            let tx_c = tx.clone();
            let repo = dir.path().to_path_buf();
            let bad_dir = non_git.path().to_path_buf();
            let mut ids = Vec::new();
            let handle = s.spawn(move || {
                for i in 0..12 {
                    let task = match (t + i) % 4 {
                        0 => GitTask::RefreshStatus {
                            repo_root: repo.clone(),
                        },
                        1 => GitTask::BlameLine {
                            repo_root: repo.clone(),
                            rel_path: "main.rs".to_string(),
                            line_1based: 1,
                        },
                        2 => GitTask::ListBranches {
                            repo_root: repo.clone(),
                        },
                        _ => GitTask::RefreshStatus {
                            repo_root: bad_dir.clone(),
                        },
                    };
                    let tx_inner = tx_c.clone();
                    let id = worker_ref
                        .submit(task, move |id, res| {
                            let _ = tx_inner.send((id, res));
                        })
                        .expect("worker active");
                    ids.push(id);
                }
                ids
            });
            expected_ids.extend(handle.join().unwrap());
        }
    });

    assert_eq!(expected_ids.len(), 48);
    let mut received = 0usize;
    for _ in 0..48 {
        let (id, res) = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("burst task result");
        assert!(expected_ids.contains(&id));
        match res {
            GitTaskResult::Status(Ok(st)) => assert_eq!(st.branch.as_deref(), Some("main")),
            GitTaskResult::Status(Err(GitScmError::NotGitRepo)) => {}
            GitTaskResult::BlameLine {
                result: Ok(Some(b)),
                ..
            } => {
                assert_eq!(b.author, "Challenger");
            }
            GitTaskResult::Branches(Ok(bs)) => assert!(bs.iter().any(|b| b.name == "main")),
            other => panic!("unexpected burst result: {other:?}"),
        }
        received += 1;
    }
    assert_eq!(received, 48);

    // Dropping worker while tasks may still finish joins cleanly without deadlock or panic
    drop(worker);
}

#[test]
fn malformed_blame_lines_and_annotation_edge_cases() {
    let malformed = "\
\torphan content line without header\n\
shortsha 1 1 1\n\
zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz 1 1 1\n\
0123456789abcdef0123456789abcdef01234567 1 not_a_num 1\n\
0123456789abcdef0123456789abcdef01234567 2 2 1\n\
author \n\
author-time invalid_ts\n\
\tauthor Spoofed Header Inside Code\n\
0000000000000000000000000000000000000000 3 3 1\n\
author Not Committed Yet\n\
author-time 1700000000\n\
summary \n\
\tlet x = 1;\n\
0123456789abcdef0123456789abcdef01234567 4 4 1\n\
author Truncated Without Content Line\n";

    let parsed = parse_blame_porcelain(malformed);
    assert_eq!(parsed.len(), 2);

    // Entry 0: empty author, invalid timestamp -> 0, empty summary, content starting with `\tauthor `
    assert_eq!(parsed[0].line_1based, 2);
    assert_eq!(parsed[0].author, "");
    assert_eq!(parsed[0].author_time, 0);
    assert_eq!(parsed[0].summary, "");
    assert!(!parsed[0].is_uncommitted);
    // Missing author falls back to "Unknown", missing summary omits bullet, future clock skew clamps to "just now"
    assert_eq!(
        format_blame_annotation(&parsed[0], -100),
        "Unknown, just now"
    );
    assert_eq!(
        format_blame_annotation(&parsed[0], 3600),
        "Unknown, 1 hour ago"
    );

    // Entry 1: uncommitted SHA
    assert_eq!(parsed[1].line_1based, 3);
    assert!(parsed[1].is_uncommitted);
    assert_eq!(
        format_blame_annotation(&parsed[1], 1_700_000_500),
        "You, Uncommitted changes"
    );
}

#[test]
fn nested_diff3_and_crlf_merge_conflict_edge_cases() {
    // 1. CRLF conflict with diff3 base, empty side, and no trailing newline on final marker
    let crlf_doc = "header\r\n<<<<<<< ours\r\ncur1\r\ncur2\r\n||||||| base\r\nbase1\r\n=======\r\n>>>>>>> theirs";
    let regions = parse_conflicts(crlf_doc);
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].current_label, "ours");
    assert_eq!(regions[0].incoming_label, "theirs");
    assert_eq!(regions[0].base_line, Some(4));
    assert_eq!(regions[0].current_text, "cur1\ncur2");
    assert_eq!(regions[0].incoming_text, "");

    let resolved_cur = resolve_conflict(crlf_doc, 0, ConflictChoice::Current).unwrap();
    assert_eq!(resolved_cur, "header\r\ncur1\r\ncur2\r\n");

    let resolved_inc = resolve_conflict(crlf_doc, 0, ConflictChoice::Incoming).unwrap();
    assert_eq!(resolved_inc, "header\r\n");

    let resolved_both = resolve_conflict(crlf_doc, 0, ConflictChoice::Both).unwrap();
    assert_eq!(resolved_both, "header\r\ncur1\r\ncur2\r\n");

    // 2. Nested & malformed markers + non-marker lookalikes (`<<<<<<<foo`, `|||||||bar`, `======= `, `>>>>>>>baz`)
    let nested_and_malformed = "\
<<<<<<<foo\n\
not a conflict\n\
======= \n\
>>>>>>>baz\n\
<<<<<<< outer_unclosed\n\
outer_line\n\
<<<<<<< inner_a\n\
inner_cur\n\
||||||| inner_base\n\
inner_b\n\
=======\n\
inner_inc\n\
>>>>>>> inner_theirs\n\
=======\n\
orphan_after\n\
>>>>>>> outer_end\n\
<<<<<<< dangling_eof\n\
unfinished\n";

    let parsed = parse_conflicts(nested_and_malformed);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].current_label, "inner_a");
    assert_eq!(parsed[0].incoming_label, "inner_theirs");
    assert_eq!(parsed[0].current_text, "inner_cur");
    assert_eq!(parsed[0].incoming_text, "inner_inc");

    let (resolved, anchor) = resolve_conflict_at_line(
        nested_and_malformed,
        parsed[0].separator_line,
        ConflictChoice::Both,
    )
    .unwrap();
    assert_eq!(anchor, parsed[0].start_line);
    assert!(resolved.contains("inner_cur\ninner_inc\n"));
    assert_eq!(conflict_at_line(&parsed, 0), None);
    assert_eq!(next_conflict_line(&parsed, 100), Some(parsed[0].start_line));
    assert_eq!(prev_conflict_line(&parsed, 0), Some(parsed[0].start_line));

    // Side-by-side diff on CRLF / no-trailing-newline preserves text without trailing `\r`
    let sbs = compute_side_by_side_diff("x\r\ny", "x\r\nz\r\n");
    assert_eq!(sbs.len(), 2);
    assert_eq!(sbs[0].left_text.as_deref(), Some("x"));
    assert_eq!(sbs[1].left_text.as_deref(), Some("y"));
    assert_eq!(sbs[1].right_text.as_deref(), Some("z"));
}

#[test]
fn empty_to_nonempty_hunk_path_with_b_slash_and_porcelain_edge_cases() {
    use lumen_core::git_scm::parse_porcelain_z_status;

    let raw = b"## HEAD (no branch)\0\
        RM new_name.txt\0old_name.txt\0\
        DD both_del.txt\0\
        AU added_us.txt\0\
        UA added_them.txt\0\
        DU del_us.txt\0\
        UD del_them.txt\0\
        AA both_add.txt\0";
    let report = parse_porcelain_z_status(raw, Path::new("/repo"));
    assert_eq!(report.branch, None);
    assert_eq!(report.staged.len(), 1);
    assert_eq!(report.staged[0].kind, GitFileStatusKind::Renamed);
    assert_eq!(report.staged[0].orig_path.as_deref(), Some("old_name.txt"));
    assert_eq!(report.changes.len(), 1);
    assert_eq!(report.changes[0].kind, GitFileStatusKind::Modified);
    assert_eq!(report.conflicted.len(), 6);

    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("empty_and_bslash");
    init_test_repo(dir.path());

    // Tracked empty file -> populated -> empty via hunk stage/unstage, plus path containing " b/"
    let empty_rel = "empty.txt";
    let bslash_rel = "foo b/bar.txt";
    fs::write(dir.path().join(empty_rel), "").unwrap();
    fs::create_dir_all(dir.path().join("foo b")).unwrap();
    fs::write(dir.path().join(bslash_rel), "one\ntwo\n").unwrap();
    git_stage_file(dir.path(), empty_rel).unwrap();
    git_stage_file(dir.path(), bslash_rel).unwrap();
    run_git(dir.path(), &["commit", "-m", "base"]);

    fs::write(dir.path().join(empty_rel), "added1\nadded2\n").unwrap();
    let h_add = compute_hunks("", "added1\nadded2\n", 3);
    assert_eq!(h_add.len(), 1);
    git_stage_hunk(dir.path(), empty_rel, &h_add[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), empty_rel)
            .unwrap()
            .as_deref(),
        Some("added1\nadded2\n")
    );
    git_unstage_hunk(dir.path(), empty_rel, &h_add[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), empty_rel)
            .unwrap()
            .as_deref(),
        Some("")
    );

    fs::write(dir.path().join(bslash_rel), "one_mod\ntwo\n").unwrap();
    let h_bs = compute_hunks("one\ntwo\n", "one_mod\ntwo\n", 1);
    git_stage_hunk(dir.path(), bslash_rel, &h_bs[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), bslash_rel)
            .unwrap()
            .as_deref(),
        Some("one_mod\ntwo\n")
    );
}
