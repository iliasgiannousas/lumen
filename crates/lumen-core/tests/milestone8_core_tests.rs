use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use lumen_core::{
    CommandId, CommandMatcher, DiffMarkers, GitConfig, GitHeadStatus, LineDiffKind, LumenConfig,
    MAX_GIT_DIFF_BYTES, MAX_GIT_DIFF_LINES, TerminalConfig, builtin_commands, compute_line_diff,
    compute_line_diff_guarded, default_config_toml, exceeds_diff_caps, fetch_git_head_content,
    load_config_from_path, to_git_relative_path,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "lumen_m8_core_{prefix}_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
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

#[test]
fn pure_additions_deletions_bof_mid_eof_and_paired_replaces() {
    // Pure additions
    let added = compute_line_diff("a\nc\n", "a\nb1\nb2\nc\nd\n");
    assert_eq!(added.added_count, 3);
    assert_eq!(added.modified_count, 0);
    assert_eq!(added.deleted_count, 0);
    assert_eq!(added.lines.get(&1), Some(&LineDiffKind::Added));
    assert_eq!(added.lines.get(&2), Some(&LineDiffKind::Added));
    assert_eq!(added.lines.get(&4), Some(&LineDiffKind::Added));
    assert!(added.deleted_after.is_empty());

    // Pure deletion at BOF -> line 0 Deleted marker
    let bof_del = compute_line_diff("gone0\ngone1\nkeep\n", "keep\n");
    assert_eq!(bof_del.deleted_count, 2);
    assert_eq!(bof_del.added_count, 0);
    assert_eq!(bof_del.modified_count, 0);
    assert_eq!(bof_del.lines.get(&0), Some(&LineDiffKind::Deleted));
    assert!(bof_del.deleted_after.is_empty());

    // Pure deletions mid-file and at EOF -> deleted_after seams
    let mid_eof_del = compute_line_diff("0\n1\n2\n3\n4\n", "0\n3\n");
    assert_eq!(mid_eof_del.deleted_count, 3);
    assert_eq!(mid_eof_del.added_count, 0);
    assert_eq!(mid_eof_del.modified_count, 0);
    assert!(mid_eof_del.lines.is_empty());
    assert!(mid_eof_del.deleted_after.contains(&0));
    assert!(mid_eof_del.deleted_after.contains(&1));

    // Paired replace with surplus Added
    let replace_add = compute_line_diff("a\nb\nc\n", "a\nB1\nB2\nB3\nc\n");
    assert_eq!(replace_add.modified_count, 1);
    assert_eq!(replace_add.added_count, 2);
    assert_eq!(replace_add.deleted_count, 0);
    assert_eq!(replace_add.lines.get(&1), Some(&LineDiffKind::Modified));
    assert_eq!(replace_add.lines.get(&2), Some(&LineDiffKind::Added));
    assert_eq!(replace_add.lines.get(&3), Some(&LineDiffKind::Added));
    assert!(replace_add.deleted_after.is_empty());

    // Paired replace with surplus Deleted
    let replace_del = compute_line_diff("a\nb1\nb2\nb3\nb4\nc\n", "a\nB1\nB2\nc\n");
    assert_eq!(replace_del.modified_count, 2);
    assert_eq!(replace_del.added_count, 0);
    assert_eq!(replace_del.deleted_count, 2);
    assert_eq!(replace_del.lines.get(&1), Some(&LineDiffKind::Modified));
    assert_eq!(replace_del.lines.get(&2), Some(&LineDiffKind::Modified));
    assert!(replace_del.deleted_after.contains(&2));
}

#[test]
fn crlf_and_cr_normalization_parity() {
    let lf = "alpha\nbeta\ngamma\ndelta\n";
    let crlf = "alpha\r\nbeta\r\ngamma\r\ndelta\r\n";
    let cr = "alpha\rbeta\rgamma\rdelta\r";

    assert!(compute_line_diff(lf, crlf).is_empty());
    assert!(compute_line_diff(crlf, lf).is_empty());
    assert!(compute_line_diff(crlf, cr).is_empty());

    // Real single-line edit between CRLF head and LF working text only marks that line
    let edited = compute_line_diff(crlf, "alpha\nbeta_edited\ngamma\ndelta\n");
    assert_eq!(edited.modified_count, 1);
    assert_eq!(edited.added_count, 0);
    assert_eq!(edited.deleted_count, 0);
    assert_eq!(edited.lines.len(), 1);
    assert_eq!(edited.lines.get(&1), Some(&LineDiffKind::Modified));
}

#[test]
fn hunk_navigation_and_wrap_around() {
    let empty = DiffMarkers::default();
    assert!(empty.is_empty());
    assert!(empty.hunk_start_lines().is_empty());
    assert_eq!(empty.next_hunk_line(0), None);
    assert_eq!(empty.prev_hunk_line(10), None);

    // Build a multi-hunk diff:
    // - BOF deletion at line 0
    // - contiguous modified+added lines at 2..=4 (single hunk start at 2)
    // - deletion seam after line 6
    // - addition at line 9
    let head = "gone_top\nkeep0\nkeep1\nold2\nold3\nkeep4\nkeep5\ngone_mid\nkeep6\nkeep7\n";
    let work = "keep0\nkeep1\nnew2\nnew3\nadded4\nkeep4\nkeep5\nkeep6\nkeep7\nadded9\n";
    let markers = compute_line_diff(head, work);

    let starts = markers.hunk_start_lines();
    assert_eq!(starts, vec![0, 2, 6, 9]);

    assert_eq!(markers.next_hunk_line(0), Some(2));
    assert_eq!(markers.next_hunk_line(2), Some(6));
    assert_eq!(markers.next_hunk_line(3), Some(6));
    assert_eq!(markers.next_hunk_line(6), Some(9));
    assert_eq!(markers.next_hunk_line(9), Some(0)); // wraps forward

    assert_eq!(markers.prev_hunk_line(9), Some(6));
    assert_eq!(markers.prev_hunk_line(6), Some(2));
    assert_eq!(markers.prev_hunk_line(4), Some(2));
    assert_eq!(markers.prev_hunk_line(2), Some(0));
    assert_eq!(markers.prev_hunk_line(0), Some(9)); // wraps backward
}

#[test]
fn safe_caps_and_guarded_diff_behavior() {
    let at_byte_cap = "x".repeat(MAX_GIT_DIFF_BYTES);
    assert!(!exceeds_diff_caps(&at_byte_cap));
    let over_byte_cap = "x".repeat(MAX_GIT_DIFF_BYTES + 1);
    assert!(exceeds_diff_caps(&over_byte_cap));
    assert!(compute_line_diff_guarded(Some("x"), &over_byte_cap, false).is_empty());
    assert!(compute_line_diff_guarded(Some(&over_byte_cap), "x", false).is_empty());

    let at_line_cap = "a\n".repeat(MAX_GIT_DIFF_LINES);
    assert!(!exceeds_diff_caps(&at_line_cap));
    let over_line_cap = "a\n".repeat(MAX_GIT_DIFF_LINES + 1);
    assert!(exceeds_diff_caps(&over_line_cap));
    assert!(compute_line_diff_guarded(Some(&at_line_cap), &over_line_cap, false).is_empty());
    assert!(compute_line_diff_guarded(Some(&over_line_cap), &at_line_cap, false).is_empty());

    assert!(exceeds_diff_caps("hello\0world"));
    assert!(compute_line_diff_guarded(Some("hello"), "hello\0world", false).is_empty());
    assert!(compute_line_diff_guarded(Some("hello\0"), "hello", false).is_empty());

    // None head with is_untracked = false yields empty markers; is_untracked = true marks all Added
    assert!(compute_line_diff_guarded(None, "line0\nline1\n", false).is_empty());
    let untracked = compute_line_diff_guarded(None, "line0\nline1\n", true);
    assert_eq!(untracked.added_count, 2);
    assert_eq!(untracked.lines.get(&0), Some(&LineDiffKind::Added));
    assert_eq!(untracked.lines.get(&1), Some(&LineDiffKind::Added));

    // Untracked still obeys caps
    assert!(compute_line_diff_guarded(None, &over_line_cap, true).is_empty());
    assert!(compute_line_diff_guarded(None, "bin\0data", true).is_empty());
}

#[test]
fn to_git_relative_path_uses_forward_slashes_and_rejects_outside() {
    assert_eq!(
        to_git_relative_path(
            Path::new("/workspace/project"),
            Path::new("/workspace/project/crates/lumen-core/src/lib.rs"),
        ),
        Some("crates/lumen-core/src/lib.rs".to_string())
    );
    assert_eq!(
        to_git_relative_path(
            Path::new("/workspace/project"),
            Path::new("/workspace/project"),
        ),
        None
    );
    assert_eq!(
        to_git_relative_path(
            Path::new("/workspace/project"),
            Path::new("/workspace/other/file.rs"),
        ),
        None
    );
    assert_eq!(
        to_git_relative_path(
            Path::new("/workspace/project"),
            Path::new("/workspace/project/src/../README.md"),
        ),
        Some("README.md".to_string())
    );
}

#[test]
fn fetch_git_head_content_handles_non_git_and_real_git_repo() {
    let temp = TempDirGuard::new("git_head");

    // Empty path returns NotGitRepo without panicking
    let empty_res = fetch_git_head_content(Path::new(""));
    assert_eq!(empty_res.status, GitHeadStatus::NotGitRepo);
    assert!(empty_res.head_text.is_none());

    // Non-Git temp directory degrades silently
    let non_git_dir = temp.path().join("non_git");
    fs::create_dir_all(&non_git_dir).unwrap();
    let non_git_file = non_git_dir.join("notes.txt");
    fs::write(&non_git_file, "hello world\n").unwrap();

    let non_git_res = fetch_git_head_content(&non_git_file);
    assert!(matches!(
        non_git_res.status,
        GitHeadStatus::NotGitRepo | GitHeadStatus::GitUnavailable
    ));
    assert!(non_git_res.head_text.is_none());

    let git_available = Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !git_available {
        return;
    }

    let repo = temp.path().join("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init"]);
    run_git(&["config", "user.email", "tester@example.com"]);
    run_git(&["config", "user.name", "Lumen Tester"]);

    fs::write(repo.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
    let tracked_file = repo.join("src/lib.rs");
    let head_body = "pub fn answer() -> u32 {\n    42\n}\n";
    fs::write(&tracked_file, head_body).unwrap();

    run_git(&["add", ".gitignore", "src/lib.rs"]);
    run_git(&["commit", "-m", "initial commit"]);

    // Modify working copy on disk; HEAD baseline must still match committed text
    fs::write(&tracked_file, "pub fn answer() -> u32 {\n    99\n}\n").unwrap();
    let tracked_res = fetch_git_head_content(&tracked_file);
    assert_eq!(tracked_res.status, GitHeadStatus::Tracked);
    assert_eq!(tracked_res.head_text.as_deref(), Some(head_body));
    assert_eq!(tracked_res.relative_path.as_deref(), Some("src/lib.rs"));
    assert!(tracked_res.repo_root.is_some());

    // Dot-segment path still resolves cleanly
    let dot_res = fetch_git_head_content(&repo.join("src/../src/lib.rs"));
    assert_eq!(dot_res.status, GitHeadStatus::Tracked);
    assert_eq!(dot_res.relative_path.as_deref(), Some("src/lib.rs"));

    // Untracked file
    let untracked_file = repo.join("src/new_mod.rs");
    fs::write(&untracked_file, "pub fn fresh() {}\n").unwrap();
    let untracked_res = fetch_git_head_content(&untracked_file);
    assert_eq!(untracked_res.status, GitHeadStatus::Untracked);
    assert_eq!(untracked_res.head_text, None);
    assert_eq!(
        untracked_res.relative_path.as_deref(),
        Some("src/new_mod.rs")
    );

    // Ignored file
    let ignored_file = repo.join("debug.log");
    fs::write(&ignored_file, "ignored line\n").unwrap();
    let ignored_res = fetch_git_head_content(&ignored_file);
    assert_eq!(ignored_res.status, GitHeadStatus::Ignored);
    assert_eq!(ignored_res.head_text, None);

    // Oversized file (> 1 MB)
    let huge_file = repo.join("huge.txt");
    fs::write(&huge_file, vec![b'z'; MAX_GIT_DIFF_BYTES + 1]).unwrap();
    let huge_res = fetch_git_head_content(&huge_file);
    assert_eq!(huge_res.status, GitHeadStatus::TooLarge);
    assert_eq!(huge_res.head_text, None);

    // Relative path resolution against current_dir if running inside a git worktree
    if Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let rel_res = fetch_git_head_content(Path::new("Cargo.toml"));
        assert!(matches!(
            rel_res.status,
            GitHeadStatus::Tracked | GitHeadStatus::Untracked
        ));
    }
}

#[test]
fn config_terminal_and_git_defaults_parsing_sanitize_and_roundtrip() {
    let default_cfg = LumenConfig::default();
    assert_eq!(
        default_cfg.terminal,
        TerminalConfig {
            shell: String::new(),
            height: 220.0,
            scrollback_lines: 1000,
            font_size: 14.0,
            line_height: 20.0,
            auto_start: false,
        }
    );
    assert_eq!(
        default_cfg.git,
        GitConfig {
            diff_markers: true,
            ..GitConfig::default()
        }
    );

    let parsed_default: LumenConfig =
        toml::from_str(default_config_toml()).expect("parse default_config_toml");
    assert_eq!(parsed_default, default_cfg);

    let temp = TempDirGuard::new("config");
    let cfg_path = temp.path().join("config.toml");

    // Partial/custom values + out-of-bounds clamping via load_config_from_path
    fs::write(
        &cfg_path,
        r#"
[terminal]
shell = "/bin/zsh"
height = 50.0
scrollback_lines = 999999
font_size = 999.0
line_height = 2.0
auto_start = true

[git]
diff_markers = false
"#,
    )
    .unwrap();

    let (loaded, warning) = load_config_from_path(&cfg_path);
    assert!(warning.is_none());
    assert_eq!(loaded.terminal.shell, "/bin/zsh");
    assert_eq!(loaded.terminal.height, 100.0);
    assert_eq!(loaded.terminal.scrollback_lines, 50_000);
    assert_eq!(loaded.terminal.font_size, 48.0);
    assert_eq!(loaded.terminal.line_height, 10.0);
    assert!(loaded.terminal.auto_start);
    assert!(!loaded.git.diff_markers);

    // Direct sanitize() handles NaN, infinity, negative, and upper-clamped values
    let mut dirty = LumenConfig::default();
    dirty.terminal.height = f32::NAN;
    dirty.terminal.scrollback_lines = 10;
    dirty.terminal.font_size = f32::INFINITY;
    dirty.terminal.line_height = -5.0;
    dirty.sanitize();
    assert_eq!(dirty.terminal.height, 220.0);
    assert_eq!(dirty.terminal.scrollback_lines, 100);
    assert_eq!(dirty.terminal.font_size, 14.0);
    assert_eq!(dirty.terminal.line_height, 20.0);

    dirty.terminal.height = 5000.0;
    dirty.sanitize();
    assert_eq!(dirty.terminal.height, 800.0);
}

#[test]
fn milestone8_commands_registered_and_searchable() {
    let expected = [
        (
            CommandId::TerminalToggle,
            "Terminal: Toggle Panel",
            Some("Ctrl+`"),
        ),
        (CommandId::TerminalRestart, "Terminal: Restart Shell", None),
        (CommandId::TerminalClear, "Terminal: Clear Scrollback", None),
        (CommandId::GitRefreshDiff, "Git: Refresh Diff Markers", None),
        (
            CommandId::GitToggleDiffMarkers,
            "Git: Toggle Gutter Diff Markers",
            None,
        ),
        (CommandId::GitNextChange, "Git: Next Change", None),
        (CommandId::GitPrevChange, "Git: Previous Change", None),
    ];

    let all = builtin_commands();
    assert_eq!(all.len(), lumen_core::all_command_ids().len());

    let mut matcher = CommandMatcher::new();
    for (id, label, shortcut) in expected {
        let entry = all
            .iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("missing command {id:?}"));
        assert_eq!(entry.label, label);
        assert_eq!(entry.shortcut_hint, shortcut);

        let hits = matcher.search(label);
        assert!(
            hits.iter().any(|m| m.entry.id == id),
            "CommandMatcher should match {label}"
        );
    }
}
