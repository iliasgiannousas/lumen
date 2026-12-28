use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use lumen_core::{
    CommandId, CommandMatcher, DEFAULT_MAX_PER_FILE, DEFAULT_MAX_TOTAL_MATCHES, FileSearchGroup,
    LumenConfig, MAX_PREVIEW_CHARS, SearchConfig, SearchOptions, SearchReport, all_command_ids,
    builtin_commands, default_config_toml, load_config_from_path, run_project_search,
    run_project_search_with_progress, save_config_to_path,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_m7_search_{prefix}_{pid}_{id}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn short_circuits_empty_query_zero_caps_and_missing_root() {
    let dir = TempDirGuard::new("short_circuit");
    fs::write(dir.path.join("a.txt"), "hello world\n").unwrap();

    let empty = run_project_search(
        &dir.path,
        &SearchOptions {
            query: String::new(),
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(empty, SearchReport::default());

    let zero_total = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "hello".to_string(),
            max_total_matches: 0,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(zero_total, SearchReport::default());

    let zero_per_file = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "hello".to_string(),
            max_per_file: 0,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(zero_per_file, SearchReport::default());

    let missing = run_project_search(
        &dir.path.join("does_not_exist"),
        &SearchOptions {
            query: "hello".to_string(),
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(missing, SearchReport::default());
}

#[test]
fn literal_search_case_sensitivity_and_multi_match_per_line() {
    let dir = TempDirGuard::new("literal");
    fs::create_dir_all(dir.path.join("src")).unwrap();
    fs::write(
        dir.path.join("src/sample.rs"),
        "    let foo = Foo + foo;\r\n    let metachar = \"foo[bar](1)\";\n",
    )
    .unwrap();

    // Case-insensitive literal search finds all 3 `foo`/`Foo` on line 0 plus 1 on line 1.
    let ci = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "foo".to_string(),
            case_sensitive: false,
            use_regex: false,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(ci.files_matched, 1);
    assert_eq!(ci.total_matches, 4);
    assert!(!ci.truncated);
    assert!(!ci.cancelled);
    assert_eq!(ci.groups[0].relative_path, "src/sample.rs");
    let hits = &ci.groups[0].matches;
    assert_eq!(hits.len(), 4);
    assert_eq!(
        (hits[0].line, hits[0].col_start, hits[0].col_end),
        (0, 8, 11)
    );
    assert_eq!(
        (hits[1].line, hits[1].col_start, hits[1].col_end),
        (0, 14, 17)
    );
    assert_eq!(
        (hits[2].line, hits[2].col_start, hits[2].col_end),
        (0, 20, 23)
    );
    assert_eq!(
        (hits[3].line, hits[3].col_start, hits[3].col_end),
        (1, 20, 23)
    );
    assert_eq!(hits[0].byte_line_preview, "let foo = Foo + foo;");
    assert_eq!(
        &hits[0].byte_line_preview[hits[0].preview_match_range.clone()],
        "foo"
    );
    assert_eq!(
        &hits[1].byte_line_preview[hits[1].preview_match_range.clone()],
        "Foo"
    );

    // Case-sensitive skips `Foo`.
    let cs = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "foo".to_string(),
            case_sensitive: true,
            use_regex: false,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(cs.total_matches, 3);

    // Literal search treats regex metacharacters as fixed strings.
    let meta = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "foo[bar](1)".to_string(),
            case_sensitive: true,
            use_regex: false,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(meta.total_matches, 1);
    assert_eq!(meta.groups[0].matches[0].line, 1);
}

#[test]
fn regex_search_and_invalid_regex_returns_error() {
    let dir = TempDirGuard::new("regex");
    fs::write(
        dir.path.join("code.rs"),
        "fn alpha_1() {}\nfn beta_22() {}\nfn Gamma_3() {}\n",
    )
    .unwrap();

    let res = run_project_search(
        &dir.path,
        &SearchOptions {
            query: r"\b[a-z]+_\d+".to_string(),
            case_sensitive: true,
            use_regex: true,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(res.total_matches, 2);

    let ci_res = run_project_search(
        &dir.path,
        &SearchOptions {
            query: r"\b[a-z]+_\d+".to_string(),
            case_sensitive: false,
            use_regex: true,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(ci_res.total_matches, 3);

    let invalid = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "[foo".to_string(),
            case_sensitive: false,
            use_regex: true,
            ..SearchOptions::default()
        },
        || false,
    );
    assert!(invalid.is_err());
    assert!(!invalid.unwrap_err().is_empty());
}

#[test]
fn skips_binary_files_gitignore_and_standard_dirs() {
    let dir = TempDirGuard::new("ignores");
    let root = &dir.path;
    fs::write(root.join(".gitignore"), "*.log\nignored_dir/\n").unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("target/debug")).unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(root.join("ignored_dir")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();

    fs::write(root.join("src/keep.rs"), "needle in rust\n").unwrap();
    fs::write(root.join(".env.example"), "KEY=needle\n").unwrap();
    fs::write(root.join("app.log"), "needle in log\n").unwrap();
    fs::write(root.join("ignored_dir/a.txt"), "needle in ignored\n").unwrap();
    fs::write(root.join(".git/objects/x"), "needle in git\n").unwrap();
    fs::write(root.join("target/debug/out.txt"), "needle in target\n").unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), "needle in nm\n").unwrap();
    fs::write(root.join("src/binary.dat"), b"needle\x00binary_data\n").unwrap();
    fs::write(
        root.join("src/non_utf8.txt"),
        b"prefix \xff\xfe needle suffix\n",
    )
    .unwrap();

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
    assert!(rels.contains(&"src/keep.rs"));
    assert!(rels.contains(&".env.example"));
    assert!(rels.contains(&"src/non_utf8.txt"));
    assert!(!rels.iter().any(|p| p.ends_with("binary.dat")));
    assert!(!rels.iter().any(|p| p.ends_with("app.log")));
    assert!(!rels.iter().any(|p| p.starts_with("ignored_dir/")));
    assert!(!rels.iter().any(|p| p.starts_with(".git/")));
    assert!(!rels.iter().any(|p| p.starts_with("target/")));
    assert!(!rels.iter().any(|p| p.starts_with("node_modules/")));

    // Verify non-UTF8 line preview has valid char boundaries.
    let non_utf8_group = report
        .groups
        .iter()
        .find(|g| g.relative_path == "src/non_utf8.txt")
        .unwrap();
    let hit = &non_utf8_group.matches[0];
    assert!(
        hit.byte_line_preview
            .is_char_boundary(hit.preview_match_range.start)
    );
    assert!(
        hit.byte_line_preview
            .is_char_boundary(hit.preview_match_range.end)
    );
    assert_eq!(
        &hit.byte_line_preview[hit.preview_match_range.clone()],
        "needle"
    );
}

#[test]
fn utf8_multibyte_preview_truncation_and_long_single_match_clamp() {
    let dir = TempDirGuard::new("utf8_preview");
    let prefix = "é🦀".repeat(70); // 140 chars, multi-byte
    let suffix = "中α".repeat(70); // 140 chars, multi-byte
    let line_centered = format!("   {prefix}TARGET{suffix}");

    let giant_match = "é".repeat(250);
    let line_giant_mid = format!("abcdef {giant_match} tail");
    let line_giant_start = format!("{giant_match} tail");

    fs::write(
        dir.path.join("utf8.txt"),
        format!("{line_centered}\n{line_giant_mid}\n{line_giant_start}\n"),
    )
    .unwrap();

    // 1. Windowed multibyte line around "TARGET"
    let centered = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "TARGET".to_string(),
            case_sensitive: true,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(centered.total_matches, 1);
    let hit = &centered.groups[0].matches[0];
    assert_eq!(hit.col_start, 3 + 140);
    assert_eq!(hit.col_end, 3 + 146);
    assert!(hit.byte_line_preview.chars().count() <= MAX_PREVIEW_CHARS);
    assert!(
        hit.byte_line_preview
            .is_char_boundary(hit.preview_match_range.start)
    );
    assert!(
        hit.byte_line_preview
            .is_char_boundary(hit.preview_match_range.end)
    );
    assert_eq!(
        &hit.byte_line_preview[hit.preview_match_range.clone()],
        "TARGET"
    );
    assert!(hit.byte_line_preview.starts_with("..."));
    assert!(hit.byte_line_preview.ends_with("..."));

    // 2. Single match exceeding 160 chars is clamped safely on UTF-8 char boundaries.
    let giant = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "é{10,}".to_string(),
            use_regex: true,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(giant.total_matches, 2);
    for hit in &giant.groups[0].matches {
        assert!(
            hit.byte_line_preview.chars().count() <= MAX_PREVIEW_CHARS,
            "preview exceeded 160 chars: {} ({})",
            hit.byte_line_preview.chars().count(),
            hit.byte_line_preview
        );
        assert!(hit.preview_match_range.start <= hit.preview_match_range.end);
        assert!(hit.preview_match_range.end <= hit.byte_line_preview.len());
        assert!(
            hit.byte_line_preview
                .is_char_boundary(hit.preview_match_range.start)
        );
        assert!(
            hit.byte_line_preview
                .is_char_boundary(hit.preview_match_range.end)
        );
    }
}

#[test]
fn enforces_max_per_file_and_max_total_matches_truncation() {
    let dir = TempDirGuard::new("caps");
    let many_lines = "match_token\n".repeat(15);
    fs::write(dir.path.join("a.txt"), &many_lines).unwrap();
    fs::write(dir.path.join("b.txt"), &many_lines).unwrap();
    fs::write(dir.path.join("c.txt"), &many_lines).unwrap();

    // max_per_file = 3, max_total_matches = 50 -> 3 * 3 = 9 matches, NOT truncated
    let per_file = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "match_token".to_string(),
            max_per_file: 3,
            max_total_matches: 50,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(per_file.files_matched, 3);
    assert_eq!(per_file.total_matches, 9);
    assert!(!per_file.truncated);
    assert!(per_file.groups.iter().all(|g| g.matches.len() == 3));

    // max_per_file = 4, max_total_matches = 6 -> stops at 6 matches with truncated = true
    let total_cap = run_project_search(
        &dir.path,
        &SearchOptions {
            query: "match_token".to_string(),
            max_per_file: 4,
            max_total_matches: 6,
            ..SearchOptions::default()
        },
        || false,
    )
    .unwrap();
    assert_eq!(total_cap.total_matches, 6);
    assert!(total_cap.truncated);
    assert!(!total_cap.cancelled);
}

#[test]
fn progress_batching_and_cancellation_mid_walk() {
    let dir = TempDirGuard::new("batch_cancel");
    for i in 0..25 {
        fs::write(dir.path.join(format!("file_{i:02}.txt")), "target_item\n").unwrap();
    }

    // 1. Uncancelled progress walk batches at 16 files and finishes with done = true.
    let mut batches: Vec<(Vec<FileSearchGroup>, bool)> = Vec::new();
    let report = run_project_search_with_progress(
        &dir.path,
        &SearchOptions {
            query: "target_item".to_string(),
            ..SearchOptions::default()
        },
        || false,
        |group_slice, done| {
            batches.push((group_slice.to_vec(), done));
        },
    )
    .unwrap();
    assert_eq!(report.files_matched, 25);
    assert!(!report.cancelled);
    assert!(batches.len() >= 2);
    assert!(!batches[0].1);
    assert!(batches.last().unwrap().1);
    let streamed_files: usize = batches.iter().map(|(g, _)| g.len()).sum();
    assert_eq!(streamed_files, 25);

    // 2. Cancel mid-walk halts early and never emits done = true.
    let polls = AtomicUsize::new(0);
    let mut cancelled_batches: Vec<(usize, bool)> = Vec::new();
    let cancelled_report = run_project_search_with_progress(
        &dir.path,
        &SearchOptions {
            query: "target_item".to_string(),
            ..SearchOptions::default()
        },
        || polls.fetch_add(1, Ordering::Relaxed) >= 3,
        |group_slice, done| {
            cancelled_batches.push((group_slice.len(), done));
        },
    )
    .unwrap();
    assert!(cancelled_report.cancelled);
    assert!(cancelled_report.files_matched < 25);
    assert!(cancelled_batches.iter().all(|&(_, done)| !done));
}

#[test]
fn search_config_defaults_merge_sanitize_and_commands() {
    assert_eq!(DEFAULT_MAX_TOTAL_MATCHES, 500);
    assert_eq!(DEFAULT_MAX_PER_FILE, 20);
    assert_eq!(MAX_PREVIEW_CHARS, 160);

    let default_cfg = SearchConfig::default();
    assert_eq!(default_cfg.max_results, 500);
    assert!(!default_cfg.case_sensitive);
    assert!(!default_cfg.use_regex);

    let parsed: LumenConfig = toml::from_str(default_config_toml()).unwrap();
    assert_eq!(parsed.search, SearchConfig::default());

    let dir = TempDirGuard::new("cfg_search");
    let cfg_path = dir.path.join("config.toml");
    fs::write(
        &cfg_path,
        r#"
[search]
max_results = 0
case_sensitive = true
"#,
    )
    .unwrap();
    let (loaded, warn) = load_config_from_path(&cfg_path);
    assert!(warn.is_none());
    assert_eq!(loaded.search.max_results, 1);
    assert!(loaded.search.case_sensitive);
    assert!(!loaded.search.use_regex);

    let mut upper = LumenConfig::default();
    upper.search.max_results = 50_000;
    upper.search.use_regex = true;
    save_config_to_path(&upper, &cfg_path).unwrap();
    let (reloaded, warn2) = load_config_from_path(&cfg_path);
    assert!(warn2.is_none());
    assert_eq!(reloaded.search.max_results, 10_000);
    assert!(reloaded.search.use_regex);

    // New 6 commands are present and searchable
    let cmds = builtin_commands();
    assert_eq!(cmds.len(), all_command_ids().len());
    let ids: Vec<CommandId> = cmds.iter().map(|c| c.id).collect();
    for expected in [
        CommandId::SearchFindInProject,
        CommandId::ViewSplitRight,
        CommandId::ViewSplitDown,
        CommandId::ViewFocusOtherPane,
        CommandId::ViewCloseSplitPane,
        CommandId::ViewSwitchSplitOrientation,
    ] {
        assert!(ids.contains(&expected), "missing command {expected:?}");
    }
    let mut matcher = CommandMatcher::new();
    let split_hits = matcher.search("split");
    assert!(
        split_hits
            .iter()
            .any(|m| m.entry.id == CommandId::ViewSplitRight)
    );
    assert!(
        split_hits
            .iter()
            .any(|m| m.entry.id == CommandId::ViewSplitDown)
    );
    assert!(
        matcher
            .search("find in project")
            .iter()
            .any(|m| m.entry.id == CommandId::SearchFindInProject)
    );
}
