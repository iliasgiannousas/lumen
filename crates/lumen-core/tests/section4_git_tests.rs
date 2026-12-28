use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use lumen_core::git::{GitFileStatusKind, git_badge_for_status};
use lumen_core::git_diff::{
    DiffHunkLineKind, SideBySideCellKind, build_hunk_patch, compute_hunks,
    compute_side_by_side_diff,
};
use lumen_core::git_scm::{
    GitScmError, GitTask, GitTaskResult, GitWorker, fetch_git_blame_file, fetch_git_blame_line,
    format_blame_annotation, git_checkout_branch, git_commit, git_create_branch, git_discard_file,
    git_discard_hunk, git_list_branches, git_pull, git_push, git_show_head_content,
    git_show_index_content, git_stage_file, git_stage_hunk, git_status, git_unstage_file,
    git_unstage_hunk, parse_blame_porcelain, parse_porcelain_z_status,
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
            "lumen_sec4_{prefix}_{}_{}",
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
    run_git(dir, &["config", "user.email", "test@lumen.dev"]);
    run_git(dir, &["config", "user.name", "Lumen Test"]);
    run_git(dir, &["config", "core.autocrlf", "false"]);
}

#[test]
fn compute_hunks_and_patch_formats_multiple_and_no_newline() {
    let old = (1..=20).map(|i| format!("line {i}\n")).collect::<String>();
    let mut new_lines: Vec<String> = (1..=20).map(|i| format!("line {i}\n")).collect();
    new_lines[1] = "line 2 modified\n".to_string();
    new_lines[17] = "line 18 modified\n".to_string();
    let new = new_lines.concat();

    let hunks = compute_hunks(&old, &new, 3);
    assert_eq!(hunks.len(), 2);
    assert_eq!(hunks[0].header, "@@ -1,5 +1,5 @@");
    assert_eq!(hunks[1].header, "@@ -15,6 +15,6 @@");
    assert!(hunks[0].contains_new_line(1));
    assert!(!hunks[0].contains_new_line(17));
    assert!(hunks[1].contains_new_line(17));
    assert_eq!(hunks[0].added_count(), 1);
    assert_eq!(hunks[0].removed_count(), 1);
    assert_eq!(hunks[0].lines[0].kind, DiffHunkLineKind::Context);
    assert_eq!(hunks[0].lines[1].kind, DiffHunkLineKind::Removed);
    assert_eq!(hunks[0].lines[2].kind, DiffHunkLineKind::Added);

    let patch0 = build_hunk_patch("src/demo.txt", &hunks[0]);
    assert!(patch0.starts_with("diff --git a/src/demo.txt b/src/demo.txt\n"));
    assert!(patch0.contains("--- a/src/demo.txt\n+++ b/src/demo.txt\n"));
    assert!(patch0.contains("-line 2\n+line 2 modified\n"));

    // No-trailing-newline patch marker
    let no_nl_hunks = compute_hunks("alpha\nbeta", "alpha\nbeta\ngamma\n", 1);
    assert_eq!(no_nl_hunks.len(), 1);
    let no_nl_patch = build_hunk_patch("no_nl.txt", &no_nl_hunks[0]);
    assert!(no_nl_patch.contains("\\ No newline at end of file\n"));
}

#[test]
fn side_by_side_diff_aligns_modified_added_and_removed_rows() {
    let old = "a\nb1\nb2\nc\nd\n";
    let new = "a\nB1\nc\nx\ny\nd\n";
    let rows = compute_side_by_side_diff(old, new);

    assert_eq!(rows.len(), 7);
    // Row 0: 'a' equal
    assert_eq!(rows[0].left_line, Some(1));
    assert_eq!(rows[0].right_line, Some(1));
    assert_eq!(rows[0].left_kind, SideBySideCellKind::Context);
    assert_eq!(rows[0].right_kind, SideBySideCellKind::Context);

    // Row 1: b1 -> B1 modified
    assert_eq!(rows[1].left_kind, SideBySideCellKind::Modified);
    assert_eq!(rows[1].right_kind, SideBySideCellKind::Modified);
    assert_eq!(rows[1].left_text.as_deref(), Some("b1"));
    assert_eq!(rows[1].right_text.as_deref(), Some("B1"));

    // Row 2: b2 removed on left, empty on right
    assert_eq!(rows[2].left_kind, SideBySideCellKind::Removed);
    assert_eq!(rows[2].right_kind, SideBySideCellKind::Empty);
    assert_eq!(rows[2].right_line, None);

    // Row 3: 'c' equal
    assert_eq!(rows[3].left_kind, SideBySideCellKind::Context);

    // Rows 4 & 5: x, y added on right, empty on left
    assert_eq!(rows[4].left_kind, SideBySideCellKind::Empty);
    assert_eq!(rows[4].right_kind, SideBySideCellKind::Added);
    assert_eq!(rows[4].right_text.as_deref(), Some("x"));
    assert_eq!(rows[5].right_text.as_deref(), Some("y"));
}

#[test]
fn parse_porcelain_z_status_handles_sections_renames_and_conflicts() {
    let raw = b"## main...origin/main [ahead 2, behind 1]\0\
        MM src/lib.rs\0\
        A  src/new file.rs\0\
        R  src/renamed.rs\0src/old name.rs\0\
        UU src/conflict.rs\0\
        ?? untracked.txt\0\
        !! ignored.log\0";

    let report = parse_porcelain_z_status(raw, Path::new("/repo"));
    assert_eq!(report.branch.as_deref(), Some("main"));
    assert_eq!(report.upstream.as_deref(), Some("origin/main"));
    assert_eq!(report.ahead, 2);
    assert_eq!(report.behind, 1);

    assert_eq!(report.staged.len(), 3);
    assert_eq!(report.staged[0].path, "src/lib.rs");
    assert_eq!(report.staged[0].kind, GitFileStatusKind::Modified);
    assert_eq!(report.staged[1].path, "src/new file.rs");
    assert_eq!(report.staged[1].kind, GitFileStatusKind::Added);
    assert_eq!(report.staged[2].path, "src/renamed.rs");
    assert_eq!(
        report.staged[2].orig_path.as_deref(),
        Some("src/old name.rs")
    );
    assert_eq!(report.staged[2].kind, GitFileStatusKind::Renamed);

    assert_eq!(report.changes.len(), 1);
    assert_eq!(report.changes[0].path, "src/lib.rs");

    assert_eq!(report.conflicted.len(), 1);
    assert_eq!(report.conflicted[0].path, "src/conflict.rs");
    assert_eq!(report.conflicted[0].kind, GitFileStatusKind::Conflicted);

    assert_eq!(report.untracked.len(), 1);
    assert_eq!(report.untracked[0].path, "untracked.txt");

    let badges = report.badge_map();
    assert_eq!(
        badges.get("src/conflict.rs"),
        Some(&GitFileStatusKind::Conflicted)
    );
    assert_eq!(
        badges.get("untracked.txt"),
        Some(&GitFileStatusKind::Untracked)
    );
    assert_eq!(
        git_badge_for_status(GitFileStatusKind::Conflicted).code,
        '!'
    );
}

#[test]
fn parse_blame_porcelain_and_format_annotation() {
    let sample = "\
0123456789abcdef0123456789abcdef01234567 1 1 1\n\
author Alice\n\
author-time 1700000000\n\
summary Initial commit\n\
\tfn main() {}\n\
0000000000000000000000000000000000000000 2 2 1\n\
author Not Committed Yet\n\
author-time 1700003600\n\
summary Version of file\n\
\tprintln!(\"hi\");\n";

    let lines = parse_blame_porcelain(sample);
    assert_eq!(lines.len(), 2);
    assert!(!lines[0].is_uncommitted);
    assert_eq!(lines[0].author, "Alice");
    assert_eq!(lines[0].summary, "Initial commit");
    assert_eq!(lines[0].line_1based, 1);

    assert!(lines[1].is_uncommitted);
    assert_eq!(lines[1].line_1based, 2);

    let ann0 = format_blame_annotation(&lines[0], 1700000000 + 3 * 86400);
    assert_eq!(ann0, "Alice, 3 days ago • Initial commit");
    let ann1 = format_blame_annotation(&lines[1], 1700004000);
    assert_eq!(ann1, "You, Uncommitted changes");
}

#[test]
fn merge_conflict_parser_and_resolver_support_current_incoming_both_and_diff3() {
    let doc = "\
top\n\
<<<<<<< HEAD\n\
cur_a\n\
cur_b\n\
=======\n\
inc_a\n\
>>>>>>> feature\n\
middle\n\
<<<<<<< ours\n\
ours_line\n\
||||||| base\n\
base_line\n\
=======\n\
theirs_line\n\
>>>>>>> theirs\n\
bottom\n";

    let conflicts = parse_conflicts(doc);
    assert_eq!(conflicts.len(), 2);
    assert_eq!(conflicts[0].start_line, 1);
    assert_eq!(conflicts[0].separator_line, 4);
    assert_eq!(conflicts[0].end_line, 6);
    assert_eq!(conflicts[0].current_label, "HEAD");
    assert_eq!(conflicts[0].incoming_label, "feature");
    assert_eq!(conflicts[0].current_text, "cur_a\ncur_b");
    assert_eq!(conflicts[0].incoming_text, "inc_a");

    assert_eq!(conflicts[1].base_line, Some(10));
    assert_eq!(conflicts[1].current_text, "ours_line");
    assert_eq!(conflicts[1].incoming_text, "theirs_line");

    assert_eq!(conflict_at_line(&conflicts, 3), Some(0));
    assert_eq!(conflict_at_line(&conflicts, 7), None);
    assert_eq!(next_conflict_line(&conflicts, 0), Some(1));
    assert_eq!(next_conflict_line(&conflicts, 1), Some(8));
    assert_eq!(next_conflict_line(&conflicts, 8), Some(1));
    assert_eq!(prev_conflict_line(&conflicts, 8), Some(1));
    assert_eq!(prev_conflict_line(&conflicts, 1), Some(8));

    let cur_resolved = resolve_conflict(doc, 0, ConflictChoice::Current).unwrap();
    assert!(cur_resolved.starts_with("top\ncur_a\ncur_b\nmiddle\n"));
    assert_eq!(parse_conflicts(&cur_resolved).len(), 1);

    let inc_resolved = resolve_conflict(doc, 0, ConflictChoice::Incoming).unwrap();
    assert!(inc_resolved.starts_with("top\ninc_a\nmiddle\n"));

    let both_resolved = resolve_conflict(doc, 0, ConflictChoice::Both).unwrap();
    assert!(both_resolved.starts_with("top\ncur_a\ncur_b\ninc_a\nmiddle\n"));

    let (diff3_resolved, anchor) =
        resolve_conflict_at_line(doc, 11, ConflictChoice::Current).unwrap();
    assert_eq!(anchor, 8);
    assert!(diff3_resolved.ends_with("middle\nours_line\nbottom\n"));
}

#[test]
fn path_and_branch_validation_rejects_traversal_and_flags() {
    let dir = TempDirGuard::new("validation");
    assert!(matches!(
        git_stage_file(dir.path(), "../outside.txt"),
        Err(GitScmError::InvalidInput(_))
    ));
    assert!(matches!(
        git_stage_file(dir.path(), "/etc/passwd"),
        Err(GitScmError::InvalidInput(_))
    ));
    assert!(matches!(
        git_checkout_branch(dir.path(), "--orphan"),
        Err(GitScmError::InvalidInput(_))
    ));
    assert!(matches!(
        git_commit(dir.path(), "   "),
        Err(GitScmError::InvalidInput(_))
    ));
}

#[test]
fn real_git_unborn_head_stage_unstage_and_untracked_discard() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("unborn");
    init_test_repo(dir.path());

    let file = dir.path().join("hello.txt");
    fs::write(&file, "hello\n").unwrap();

    let s1 = git_status(dir.path()).unwrap();
    assert!(!s1.has_commits);
    assert_eq!(s1.branch.as_deref(), Some("main"));
    assert_eq!(s1.untracked.len(), 1);

    // Stage on unborn HEAD
    git_stage_file(dir.path(), "hello.txt").unwrap();
    let s2 = git_status(dir.path()).unwrap();
    assert_eq!(s2.staged.len(), 1);
    assert_eq!(s2.staged[0].kind, GitFileStatusKind::Added);
    assert!(s2.untracked.is_empty());

    // Unstage on unborn HEAD must fall back to `git rm --cached -- hello.txt`
    git_unstage_file(dir.path(), "hello.txt").unwrap();
    let s3 = git_status(dir.path()).unwrap();
    assert!(s3.staged.is_empty());
    assert_eq!(s3.untracked.len(), 1);

    // Discard untracked file removes it from disk
    git_discard_file(dir.path(), "hello.txt", true).unwrap();
    assert!(!file.exists());
    let s4 = git_status(dir.path()).unwrap();
    assert!(s4.is_clean());
}

#[test]
fn real_git_file_and_hunk_stage_unstage_discard_and_branches_and_blame() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("hunk_branch_blame");
    init_test_repo(dir.path());

    let file_rel = "src/app.rs";
    fs::create_dir_all(dir.path().join("src")).unwrap();
    let initial: String = (1..=20).map(|i| format!("line_{i}\n")).collect();
    fs::write(dir.path().join(file_rel), &initial).unwrap();
    git_stage_file(dir.path(), file_rel).unwrap();
    git_commit(dir.path(), "initial commit").unwrap();

    // Edit two distant hunks
    let mut edited_lines: Vec<String> = (1..=20).map(|i| format!("line_{i}\n")).collect();
    edited_lines[1] = "line_2_changed\n".to_string();
    edited_lines[17] = "line_18_changed\n".to_string();
    let edited = edited_lines.concat();
    fs::write(dir.path().join(file_rel), &edited).unwrap();

    let head_txt = git_show_head_content(dir.path(), file_rel)
        .unwrap()
        .unwrap();
    assert_eq!(head_txt, initial);

    let hunks = compute_hunks(&head_txt, &edited, 3);
    assert_eq!(hunks.len(), 2);

    // Stage only hunk 0
    git_stage_hunk(dir.path(), file_rel, &hunks[0]).unwrap();
    let st = git_status(dir.path()).unwrap();
    assert_eq!(st.staged.len(), 1);
    assert_eq!(st.changes.len(), 1);

    let index_txt = git_show_index_content(dir.path(), file_rel)
        .unwrap()
        .unwrap();
    assert!(index_txt.contains("line_2_changed"));
    assert!(!index_txt.contains("line_18_changed"));

    // Unstage hunk 0
    git_unstage_hunk(dir.path(), file_rel, &hunks[0]).unwrap();
    let st2 = git_status(dir.path()).unwrap();
    assert!(st2.staged.is_empty());
    assert_eq!(st2.changes.len(), 1);

    // Discard hunk 1 (keeping hunk 0 in working tree)
    git_discard_hunk(dir.path(), file_rel, &hunks[1]).unwrap();
    let after_discard = fs::read_to_string(dir.path().join(file_rel)).unwrap();
    assert!(after_discard.contains("line_2_changed"));
    assert!(!after_discard.contains("line_18_changed"));

    // Blame committed + uncommitted lines
    let blame_all = fetch_git_blame_file(dir.path(), file_rel).unwrap();
    assert_eq!(blame_all.len(), 20);
    assert!(!blame_all[0].is_uncommitted);
    assert!(blame_all[1].is_uncommitted);

    let blame_line1 = fetch_git_blame_line(dir.path(), file_rel, 1)
        .unwrap()
        .unwrap();
    assert_eq!(blame_line1.author, "Lumen Test");
    assert_eq!(blame_line1.summary, "initial commit");

    // Stage & unstage full file, then discard
    git_stage_file(dir.path(), file_rel).unwrap();
    assert_eq!(git_status(dir.path()).unwrap().staged.len(), 1);
    git_unstage_file(dir.path(), file_rel).unwrap();
    assert!(git_status(dir.path()).unwrap().staged.is_empty());
    git_discard_file(dir.path(), file_rel, false).unwrap();
    assert!(git_status(dir.path()).unwrap().is_clean());

    // Branch creation, listing, and switching
    git_create_branch(dir.path(), "feat/scm").unwrap();
    let branches = git_list_branches(dir.path()).unwrap();
    assert!(
        branches
            .iter()
            .any(|b| b.name == "feat/scm" && b.is_current)
    );
    assert!(branches.iter().any(|b| b.name == "main" && !b.is_current));
    git_checkout_branch(dir.path(), "main").unwrap();
    let branches_after = git_list_branches(dir.path()).unwrap();
    assert!(
        branches_after
            .iter()
            .any(|b| b.name == "main" && b.is_current)
    );
}

#[test]
fn real_git_local_bare_remote_push_and_pull() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("remote_sync");
    let bare = dir.path().join("remote.git");
    let repo_a = dir.path().join("repo_a");
    let repo_b = dir.path().join("repo_b");
    fs::create_dir_all(&bare).unwrap();
    fs::create_dir_all(&repo_a).unwrap();

    run_git(&bare, &["init", "--bare", "-b", "main"]);
    init_test_repo(&repo_a);
    fs::write(repo_a.join("README.md"), "v1\n").unwrap();
    git_stage_file(&repo_a, "README.md").unwrap();
    git_commit(&repo_a, "v1").unwrap();
    let bare_str = bare.to_string_lossy().into_owned();
    run_git(&repo_a, &["remote", "add", "origin", &bare_str]);
    run_git(&repo_a, &["push", "-u", "origin", "main"]);

    // Clone to repo_b
    run_git(
        dir.path(),
        &["clone", "-c", "core.autocrlf=false", &bare_str, "repo_b"],
    );
    run_git(&repo_b, &["config", "user.email", "b@lumen.dev"]);
    run_git(&repo_b, &["config", "user.name", "User B"]);
    run_git(&repo_b, &["config", "core.autocrlf", "false"]);

    // Push from repo_b using git_push
    fs::write(repo_b.join("README.md"), "v2 from b\n").unwrap();
    git_stage_file(&repo_b, "README.md").unwrap();
    git_commit(&repo_b, "v2").unwrap();
    git_push(&repo_b).unwrap();

    // Pull in repo_a using git_pull
    git_pull(&repo_a).unwrap();
    let synced = fs::read_to_string(repo_a.join("README.md")).unwrap();
    assert_eq!(synced, "v2 from b\n");
}

#[test]
fn git_worker_runs_tasks_off_ui_thread() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("worker");
    init_test_repo(dir.path());
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();

    let worker = GitWorker::new();
    let (tx, rx) = mpsc::channel();
    let req_id = worker
        .submit(
            GitTask::RefreshStatus {
                repo_root: dir.path().to_path_buf(),
            },
            move |id, res| {
                let _ = tx.send((id, res));
            },
        )
        .expect("submit git task");

    let (got_id, res) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("receive git worker result");
    assert_eq!(got_id, req_id);
    match res {
        GitTaskResult::Status(Ok(report)) => {
            assert_eq!(report.untracked.len(), 1);
            assert_eq!(report.untracked[0].path, "a.txt");
        }
        other => panic!("unexpected worker result: {other:?}"),
    }
}

#[test]
fn real_git_crlf_and_mixed_eol_hunk_stage_unstage_discard() {
    if !git_available() {
        return;
    }
    let dir = TempDirGuard::new("crlf_hunk_ops");
    init_test_repo(dir.path());
    run_git(dir.path(), &["config", "core.autocrlf", "false"]);

    let rel = "win.txt";
    let base: String = (1..=16).map(|i| format!("row_{i}\r\n")).collect();
    fs::write(dir.path().join(rel), &base).unwrap();
    git_stage_file(dir.path(), rel).unwrap();
    git_commit(dir.path(), "crlf base").unwrap();

    let mut edited_lines: Vec<String> = (1..=16).map(|i| format!("row_{i}\r\n")).collect();
    edited_lines[1] = "row_2_mod\r\n".to_string();
    edited_lines[14] = "row_15_mod\r\n".to_string();
    let edited = edited_lines.concat();
    fs::write(dir.path().join(rel), &edited).unwrap();

    let hunks = compute_hunks(&base, &edited, 2);
    assert_eq!(hunks.len(), 2);

    // Stage hunk 0 only, verify index preserves CRLF on both modified and untouched lines
    git_stage_hunk(dir.path(), rel, &hunks[0]).unwrap();
    let idx_after_stage = git_show_index_content(dir.path(), rel).unwrap().unwrap();
    assert!(idx_after_stage.contains("row_2_mod\r\n"));
    assert!(idx_after_stage.contains("row_15\r\n"));
    assert!(!idx_after_stage.contains("row_15_mod"));

    // Unstage hunk 0, verify index reverts to exact CRLF base
    git_unstage_hunk(dir.path(), rel, &hunks[0]).unwrap();
    let idx_after_unstage = git_show_index_content(dir.path(), rel).unwrap().unwrap();
    assert_eq!(idx_after_unstage, base);

    // Discard hunk 1 in working tree, keeping hunk 0 with CRLF intact
    git_discard_hunk(dir.path(), rel, &hunks[1]).unwrap();
    let work_after_discard = fs::read_to_string(dir.path().join(rel)).unwrap();
    assert!(work_after_discard.contains("row_2_mod\r\n"));
    assert!(work_after_discard.contains("row_15\r\n"));
    assert!(!work_after_discard.contains("row_15_mod"));

    // Mixed EOL file (LF + CRLF) also stages, unstages, and discards cleanly
    let mixed_rel = "mixed.txt";
    let mixed_base = "one\r\ntwo\nthree\r\nfour\n";
    let mixed_work = "one\r\ntwo_mod\r\nthree\r\nfour\n";
    fs::write(dir.path().join(mixed_rel), mixed_base).unwrap();
    git_stage_file(dir.path(), mixed_rel).unwrap();
    git_commit(dir.path(), "mixed base").unwrap();
    fs::write(dir.path().join(mixed_rel), mixed_work).unwrap();

    let mixed_hunks = compute_hunks(mixed_base, mixed_work, 1);
    assert_eq!(mixed_hunks.len(), 1);
    git_stage_hunk(dir.path(), mixed_rel, &mixed_hunks[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), mixed_rel)
            .unwrap()
            .as_deref(),
        Some(mixed_work)
    );
    git_unstage_hunk(dir.path(), mixed_rel, &mixed_hunks[0]).unwrap();
    assert_eq!(
        git_show_index_content(dir.path(), mixed_rel)
            .unwrap()
            .as_deref(),
        Some(mixed_base)
    );
    git_discard_hunk(dir.path(), mixed_rel, &mixed_hunks[0]).unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join(mixed_rel)).unwrap(),
        mixed_base
    );
}

#[test]
fn parse_blame_porcelain_resets_cleanly_after_truncated_header() {
    let sample = "\
0123456789abcdef0123456789abcdef01234567 1 1 1\n\
author Stale Truncated\n\
author-time 1600000000\n\
summary Truncated Without Content Line\n\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 2 2 1\n\
author Valid Author\n\
author-time 1700000000\n\
summary Valid Summary\n\
\tlet valid = true;\n";

    let parsed = parse_blame_porcelain(sample);
    assert_eq!(parsed.len(), 1);
    assert_eq!(
        parsed[0].commit_hash,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(parsed[0].line_1based, 2);
    assert_eq!(parsed[0].author, "Valid Author");
    assert_eq!(parsed[0].author_time, 1700000000);
    assert_eq!(parsed[0].summary, "Valid Summary");
    assert!(!parsed[0].is_uncommitted);
}
