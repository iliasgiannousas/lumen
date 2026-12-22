use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use lumen_core::{
    GitHeadStatus, LineDiffKind, MAX_GIT_DIFF_BYTES, MAX_GIT_DIFF_LINES, compute_line_diff,
    compute_line_diff_guarded, exceeds_diff_caps, fetch_git_head_content,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lumen_m8_ch_core_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git_is_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn init_git_repo(repo: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "challenger@example.com"]);
    run(&["config", "user.name", "Lumen Challenger"]);
}

#[test]
fn boundary_byte_and_line_caps_pure_and_in_repo() {
    assert_eq!(MAX_GIT_DIFF_BYTES, 1_048_576);
    assert_eq!(MAX_GIT_DIFF_LINES, 20_000);

    // Exact 1_048_576 bytes across 16 lines vs 1_048_577 bytes
    let exact_bytes = format!("{}\n", "a".repeat(MAX_GIT_DIFF_BYTES - 1));
    assert_eq!(exact_bytes.len(), MAX_GIT_DIFF_BYTES);
    assert!(!exceeds_diff_caps(&exact_bytes));
    let exact_diff = compute_line_diff_guarded(Some("old\n"), &exact_bytes, false);
    assert_eq!(exact_diff.modified_count, 1);

    let over_bytes = format!("{}\n", "a".repeat(MAX_GIT_DIFF_BYTES));
    assert_eq!(over_bytes.len(), MAX_GIT_DIFF_BYTES + 1);
    assert!(exceeds_diff_caps(&over_bytes));
    assert!(compute_line_diff_guarded(Some("old\n"), &over_bytes, false).is_empty());

    // Exact 20_000 lines (both with trailing newline and without) vs 20_001 lines
    let exact_20k_trailing = "x\n".repeat(MAX_GIT_DIFF_LINES);
    assert!(!exceeds_diff_caps(&exact_20k_trailing));
    let exact_20k_no_trailing = format!("{}x", "x\n".repeat(MAX_GIT_DIFF_LINES - 1));
    assert!(!exceeds_diff_caps(&exact_20k_no_trailing));

    let over_20k_trailing = "x\n".repeat(MAX_GIT_DIFF_LINES + 1);
    assert!(exceeds_diff_caps(&over_20k_trailing));
    let over_20k_no_trailing = format!("{}x", "x\n".repeat(MAX_GIT_DIFF_LINES));
    assert!(exceeds_diff_caps(&over_20k_no_trailing));
    let over_20k_crlf = "x\r\n".repeat(MAX_GIT_DIFF_LINES + 1);
    assert!(exceeds_diff_caps(&over_20k_crlf));
    let over_20k_cr = "x\r".repeat(MAX_GIT_DIFF_LINES + 1);
    assert!(exceeds_diff_caps(&over_20k_cr));

    assert!(
        compute_line_diff_guarded(Some(&exact_20k_trailing), &over_20k_no_trailing, false)
            .is_empty()
    );
    assert!(compute_line_diff_guarded(None, &over_20k_no_trailing, true).is_empty());

    if !git_is_available() {
        return;
    }

    let tmp = TempDirGuard::new("caps_repo");
    let repo = tmp.path();
    init_git_repo(repo);

    let tracked_exact = repo.join("exact_1mb.txt");
    let tracked_over = repo.join("over_1mb.txt");
    let tracked_head_over = repo.join("head_over_1mb.txt");

    fs::write(&tracked_exact, vec![b'a'; MAX_GIT_DIFF_BYTES]).unwrap();
    fs::write(&tracked_over, vec![b'b'; MAX_GIT_DIFF_BYTES + 1]).unwrap();
    fs::write(&tracked_head_over, vec![b'c'; MAX_GIT_DIFF_BYTES + 1]).unwrap();

    Command::new("git")
        .args(["add", "exact_1mb.txt", "over_1mb.txt", "head_over_1mb.txt"])
        .current_dir(repo)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "caps"])
        .current_dir(repo)
        .output()
        .unwrap();

    // Shrink head_over_1mb.txt on disk to 5 bytes; HEAD is still 1_048_577 bytes -> TooLarge
    fs::write(&tracked_head_over, "small").unwrap();

    assert_eq!(
        fetch_git_head_content(&tracked_exact).status,
        GitHeadStatus::Tracked
    );
    assert_eq!(
        fetch_git_head_content(&tracked_over).status,
        GitHeadStatus::TooLarge
    );
    assert_eq!(
        fetch_git_head_content(&tracked_head_over).status,
        GitHeadStatus::TooLarge
    );

    // Untracked byte and line caps
    let untracked_exact_bytes = repo.join("u_exact_1mb.txt");
    let untracked_over_bytes = repo.join("u_over_1mb.txt");
    let untracked_exact_lines = repo.join("u_20k.txt");
    let untracked_over_lines = repo.join("u_20001.txt");

    fs::write(&untracked_exact_bytes, vec![b'u'; MAX_GIT_DIFF_BYTES]).unwrap();
    fs::write(&untracked_over_bytes, vec![b'u'; MAX_GIT_DIFF_BYTES + 1]).unwrap();
    fs::write(&untracked_exact_lines, &exact_20k_no_trailing).unwrap();
    fs::write(&untracked_over_lines, &over_20k_no_trailing).unwrap();

    assert_eq!(
        fetch_git_head_content(&untracked_exact_bytes).status,
        GitHeadStatus::Untracked
    );
    assert_eq!(
        fetch_git_head_content(&untracked_over_bytes).status,
        GitHeadStatus::TooLarge
    );
    assert_eq!(
        fetch_git_head_content(&untracked_exact_lines).status,
        GitHeadStatus::Untracked
    );
    assert_eq!(
        fetch_git_head_content(&untracked_over_lines).status,
        GitHeadStatus::TooLarge
    );
}

#[test]
fn bof_eof_deletions_mixed_replaces_and_full_file_transitions() {
    // Combined BOF deletion, middle mixed replace (surplus delete), middle replace (surplus add), and EOF deletion
    let head = "\
bof_gone
keep_0
rep_del_0
rep_del_1
rep_del_2
keep_1
rep_add_0
keep_2
eof_gone_0
eof_gone_1
";
    let work = "\
keep_0
REP_DEL_0
keep_1
REP_ADD_0
REP_ADD_1
keep_2
";
    let m = compute_line_diff(head, work);
    assert_eq!(m.lines.get(&0), Some(&LineDiffKind::Deleted));
    assert_eq!(m.lines.get(&1), Some(&LineDiffKind::Modified));
    assert!(m.deleted_after.contains(&1));
    assert_eq!(m.lines.get(&3), Some(&LineDiffKind::Modified));
    assert_eq!(m.lines.get(&4), Some(&LineDiffKind::Added));
    assert!(m.deleted_after.contains(&5));
    assert_eq!(m.modified_count, 2);
    assert_eq!(m.added_count, 1);
    assert_eq!(m.deleted_count, 5);

    // Hunk starts: line 0 (Deleted) and line 1 (Modified) are adjacent indices 0,1 so contiguous hunk starts at 0;
    // lines 3,4 -> 3 and deleted_after(5) -> 5 are consecutive integers, so per SPEC §5.2 union coalescing
    // hunk_start_lines() yields [0, 3].
    assert_eq!(m.hunk_start_lines(), vec![0, 3]);
    assert_eq!(m.next_hunk_line(0), Some(3));
    assert_eq!(m.next_hunk_line(3), Some(0));
    assert_eq!(m.prev_hunk_line(0), Some(3));

    // When 2 unchanged lines separate an Added/Modified hunk from an EOF deletion seam, both hunks are distinct.
    let sep_head = "keep0\nold1\nkeep2\nkeep3\neof_gone\n";
    let sep_work = "keep0\nnew1\nkeep2\nkeep3\n";
    let sep = compute_line_diff(sep_head, sep_work);
    assert_eq!(sep.lines.get(&1), Some(&LineDiffKind::Modified));
    assert!(sep.deleted_after.contains(&3));
    assert_eq!(sep.hunk_start_lines(), vec![1, 3]);
    assert_eq!(sep.next_hunk_line(1), Some(3));
    assert_eq!(sep.next_hunk_line(3), Some(1));
    assert_eq!(sep.prev_hunk_line(1), Some(3));

    // Delete all lines in file
    let all_deleted = compute_line_diff("one\ntwo\nthree\n", "");
    assert_eq!(all_deleted.deleted_count, 3);
    assert_eq!(all_deleted.lines.get(&0), Some(&LineDiffKind::Deleted));
    assert!(all_deleted.deleted_after.is_empty());

    // Empty to populated
    let all_added = compute_line_diff("", "alpha\nbeta\n");
    assert_eq!(all_added.added_count, 2);
    assert_eq!(all_added.lines.get(&0), Some(&LineDiffKind::Added));
    assert_eq!(all_added.lines.get(&1), Some(&LineDiffKind::Added));

    // Replace at BOF with surplus deletions
    let bof_rep_del = compute_line_diff("h0\nh1\nh2\nkeep\n", "W0\nkeep\n");
    assert_eq!(bof_rep_del.modified_count, 1);
    assert_eq!(bof_rep_del.deleted_count, 2);
    assert_eq!(bof_rep_del.lines.get(&0), Some(&LineDiffKind::Modified));
    assert!(bof_rep_del.deleted_after.contains(&0));
}

#[test]
fn filenames_with_spaces_unicode_nonexistent_and_binary_untracked() {
    if !git_is_available() {
        return;
    }

    let tmp = TempDirGuard::new("unicode_spaces");
    let repo = tmp.path().join("repo with spaces café");
    let sub = repo.join("dir spaces 日本語");
    fs::create_dir_all(&sub).unwrap();
    init_git_repo(&repo);

    fs::write(repo.join(".gitignore"), "*ignored*\n").unwrap();
    let tracked_space_uni = sub.join("hello world_αβγ.rs");
    let head_src = "fn greet() {}\n";
    fs::write(&tracked_space_uni, head_src).unwrap();

    let tracked_bin = repo.join("tracked_bin.dat");
    fs::write(&tracked_bin, b"ELF\0\x01\x02").unwrap();

    let tracked_invalid_utf8 = repo.join("tracked_latin1.txt");
    fs::write(&tracked_invalid_utf8, b"caf\xe9").unwrap();

    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&[
        "add",
        ".gitignore",
        "dir spaces 日本語/hello world_αβγ.rs",
        "tracked_bin.dat",
        "tracked_latin1.txt",
    ]);
    run(&["commit", "-m", "unicode and spaces"]);

    // Modify working copy of unicode/spaced file
    fs::write(&tracked_space_uni, "fn greet() {}\nfn extra() {}\n").unwrap();
    let res = fetch_git_head_content(&tracked_space_uni);
    assert_eq!(res.status, GitHeadStatus::Tracked);
    assert_eq!(res.head_text.as_deref(), Some(head_src));
    assert_eq!(
        res.relative_path.as_deref(),
        Some("dir spaces 日本語/hello world_αβγ.rs")
    );

    // Tracked binary (NUL and invalid UTF-8)
    assert_eq!(
        fetch_git_head_content(&tracked_bin).status,
        GitHeadStatus::Binary
    );
    assert_eq!(
        fetch_git_head_content(&tracked_invalid_utf8).status,
        GitHeadStatus::Binary
    );

    // Untracked unicode/space file, untracked binary, untracked invalid UTF-8, ignored unicode file
    let untracked_uni = sub.join("new file Ω.txt");
    fs::write(&untracked_uni, "new\n").unwrap();
    let u_res = fetch_git_head_content(&untracked_uni);
    assert_eq!(u_res.status, GitHeadStatus::Untracked);
    assert_eq!(
        u_res.relative_path.as_deref(),
        Some("dir spaces 日本語/new file Ω.txt")
    );

    let untracked_nul = repo.join("untracked nul.bin");
    fs::write(&untracked_nul, b"hello\0world").unwrap();
    assert_eq!(
        fetch_git_head_content(&untracked_nul).status,
        GitHeadStatus::Binary
    );

    let untracked_bad_utf8 = repo.join("untracked bad.bin");
    fs::write(&untracked_bad_utf8, b"\xff\xfe\xfd").unwrap();
    assert_eq!(
        fetch_git_head_content(&untracked_bad_utf8).status,
        GitHeadStatus::Binary
    );

    let ignored_space = sub.join("my ignored file.txt");
    fs::write(&ignored_space, "skip\n").unwrap();
    assert_eq!(
        fetch_git_head_content(&ignored_space).status,
        GitHeadStatus::Ignored
    );

    // Non-existent file paths
    let missing_in_repo = sub.join("does_not_exist.rs");
    assert_eq!(
        fetch_git_head_content(&missing_in_repo).status,
        GitHeadStatus::NotGitRepo
    );
    let missing_dir_file = tmp.path().join("no_such_dir/missing.rs");
    assert_eq!(
        fetch_git_head_content(&missing_dir_file).status,
        GitHeadStatus::NotGitRepo
    );

    // Committed file deleted from disk still returns Tracked with its HEAD baseline
    fs::remove_file(&tracked_space_uni).unwrap();
    let deleted_res = fetch_git_head_content(&tracked_space_uni);
    assert_eq!(deleted_res.status, GitHeadStatus::Tracked);
    assert_eq!(deleted_res.head_text.as_deref(), Some(head_src));
}

#[test]
fn git_unavailable_empty_path_falls_back_gracefully() {
    if std::env::var_os("LUMEN_CHALLENGER_EMPTY_PATH_CHILD").is_some() {
        let dir = TempDirGuard::new("git_missing_child");
        let file = dir.path().join("sample.rs");
        fs::write(&file, "fn main() {}\n").unwrap();
        let res = fetch_git_head_content(&file);
        assert_eq!(res.status, GitHeadStatus::GitUnavailable);
        assert!(res.head_text.is_none());
        return;
    }

    let exe = std::env::current_exe().expect("current_exe");
    let out = Command::new(exe)
        .args([
            "--exact",
            "git_unavailable_empty_path_falls_back_gracefully",
            "--nocapture",
        ])
        .env("LUMEN_CHALLENGER_EMPTY_PATH_CHILD", "1")
        .env("PATH", "")
        .output()
        .expect("spawn child test");
    assert!(
        out.status.success(),
        "empty-PATH child test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
