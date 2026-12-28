use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use lumen_core::file_ops::{
    create_file, delete_path, duplicate_path, find_buffers_under_path, move_path,
    remap_open_buffers, rename_path,
};
use lumen_core::file_tree::GitIgnoreMode;
use lumen_core::file_watcher::{FileWatchEvent, FileWatcher};
use lumen_core::git::GitFileStatusKind;
use lumen_core::git_diff::compute_hunks;
use lumen_core::git_scm::{
    GitTask, GitTaskResult, GitWorker, format_blame_annotation, git_show_head_content,
};
use lumen_core::merge_conflict::{
    ConflictChoice, next_conflict_line, parse_conflicts, prev_conflict_line,
    resolve_conflict_at_line,
};
use lumen_core::recent_workspaces::{RecentWorkspaceEntry, RecentWorkspacesStore};
use lumen_core::{
    BufferManager, Document, FileTree, WorkspaceIndex, builtin_commands, default_config_toml,
    normalize_path,
};
use lumen_ui::diff_view::{
    InlineHunkDiffAction, InlineHunkDiffLayout, InlineHunkDiffState, SideBySideDiffHitTarget,
    SideBySideDiffLayout, SideBySideDiffState,
};
use lumen_ui::editor_view::{EditorView, FocusTarget, LINE_HEIGHT_LOGICAL};
use lumen_ui::palette::{PaletteAction, PaletteMode, PaletteState};
use lumen_ui::project_search_ui::SidebarMode;
use lumen_ui::scm_panel::{
    SourceControlHitTarget, SourceControlPanelLayout, SourceControlPanelState,
};
use lumen_ui::settings_panel::{
    SettingsCategory, SettingsHitTarget, SettingsPageLayout, SettingsPageState, SettingsScope,
};
use lumen_ui::sidebar::{SidebarLayout, SidebarRichHitTarget, SidebarRichOptions};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_int_s4_s5_{prefix}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_repo(repo: &Path) {
    run_git(repo, &["init"]);
    run_git(repo, &["config", "user.email", "tester@example.com"]);
    run_git(repo, &["config", "user.name", "Tester"]);
    run_git(repo, &["config", "core.autocrlf", "false"]);
}

fn submit_and_wait(worker: &GitWorker, task: GitTask) -> GitTaskResult {
    let (tx, rx) = mpsc::channel();
    worker
        .submit(task, move |_id, res| {
            let _ = tx.send(res);
        })
        .expect("submit git task");
    rx.recv_timeout(Duration::from_secs(5))
        .expect("git task result")
}

#[test]
fn integration_s4_git_scm_inline_diff_tab_blame_and_conflicts() {
    let dir = TempDirGuard::new("s4");
    init_repo(&dir.path);

    let main_rs = dir.path.join("main.rs");
    fs::write(&main_rs, "fn main() {\n    let x = 1;\n}\n").unwrap();
    run_git(&dir.path, &["add", "main.rs"]);
    run_git(&dir.path, &["commit", "-m", "initial commit"]);

    // Working tree edit + untracked file.
    fs::write(&main_rs, "fn main() {\n    let x = 99;\n}\n").unwrap();
    let notes_md = dir.path.join("notes.md");
    fs::write(&notes_md, "# notes\n").unwrap();

    let worker = GitWorker::new();
    let GitTaskResult::Status(Ok(report)) = submit_and_wait(
        &worker,
        GitTask::RefreshStatus {
            repo_root: dir.path.clone(),
        },
    ) else {
        panic!("expected git status report");
    };
    assert_eq!(report.changes.len(), 1);
    assert_eq!(report.untracked.len(), 1);

    let mut scm = SourceControlPanelState::new();
    scm.set_report(Some(report));
    let mut view = EditorView::default();
    view.resize(1280, 720, 1.0, 20);
    view.set_sidebar(true, 260.0);
    let metrics = view.metrics(20);
    let scm_layout =
        SourceControlPanelLayout::compute_below_y(&scm, &metrics, metrics.editor_top_y_px, true)
            .expect("scm layout");
    assert!(!scm_layout.rows.is_empty());
    assert_eq!(
        scm_layout.hit_test(
            scm_layout.branch_button_rect_px[0] + 4.0,
            scm_layout.branch_button_rect_px[1] + 4.0,
        ),
        Some(SourceControlHitTarget::BranchButton)
    );

    // Stage main.rs, commit, create branch, and inspect blame.
    assert!(matches!(
        submit_and_wait(
            &worker,
            GitTask::StageFile {
                repo_root: dir.path.clone(),
                rel_path: "main.rs".to_string(),
            }
        ),
        GitTaskResult::Action { message: Ok(_), .. }
    ));
    assert!(matches!(
        submit_and_wait(
            &worker,
            GitTask::Commit {
                repo_root: dir.path.clone(),
                message: "update x".to_string(),
            }
        ),
        GitTaskResult::Action { message: Ok(_), .. }
    ));
    assert!(matches!(
        submit_and_wait(
            &worker,
            GitTask::CreateBranch {
                repo_root: dir.path.clone(),
                branch: "feature/s4".to_string(),
            }
        ),
        GitTaskResult::Action { message: Ok(_), .. }
    ));
    let GitTaskResult::BlameLine {
        result: Ok(Some(blame)),
        ..
    } = submit_and_wait(
        &worker,
        GitTask::BlameLine {
            repo_root: dir.path.clone(),
            rel_path: "main.rs".to_string(),
            line_1based: 2,
        },
    )
    else {
        panic!("expected blame line");
    };
    let formatted_blame = format_blame_annotation(&blame, blame.author_time + 10);
    assert!(formatted_blame.contains("Tester"));

    // Modify again to test inline hunk card + side-by-side diff layout.
    let edited = "fn main() {\n    let x = 777;\n}\n";
    fs::write(&main_rs, edited).unwrap();
    let head = git_show_head_content(&dir.path, "main.rs")
        .unwrap()
        .unwrap();
    let hunks = compute_hunks(&head, edited, 3);
    assert_eq!(hunks.len(), 1);

    let mut inline = InlineHunkDiffState::default();
    assert!(inline.open(
        1,
        Some(main_rs.clone()),
        Some("main.rs".to_string()),
        false,
        1,
        hunks
    ));
    let pane_rect = view.build_pane_rect(metrics.editor_canvas_rect_px, 20, None);
    let inline_layout =
        InlineHunkDiffLayout::compute(&inline, &pane_rect, 0.0, 1.0).expect("inline hunk layout");
    assert_eq!(view.line_height_logical(), LINE_HEIGHT_LOGICAL);
    let close_btn = inline_layout
        .buttons
        .iter()
        .find(|b| b.action == InlineHunkDiffAction::Close)
        .unwrap();
    assert_eq!(
        inline_layout.hit_test(close_btn.rect_px[0] + 2.0, close_btn.rect_px[1] + 2.0),
        Some(InlineHunkDiffAction::Close)
    );

    let sbs = SideBySideDiffState::from_texts(
        Some(main_rs),
        "main.rs",
        "HEAD",
        &head,
        "Working Tree",
        edited,
    );
    let sbs_layout = SideBySideDiffLayout::compute(&sbs, [260.0, 28.0, 900.0, 600.0], 1.0).unwrap();
    assert_eq!(
        sbs_layout.hit_test(
            sbs_layout.close_button_rect_px[0] + 2.0,
            sbs_layout.close_button_rect_px[1] + 2.0,
        ),
        Some(SideBySideDiffHitTarget::CloseButton)
    );

    // Merge conflict parsing, navigation, and resolution.
    let conflicted = "top\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic\nbottom\n";
    let regions = parse_conflicts(conflicted);
    assert_eq!(regions.len(), 1);
    assert_eq!(next_conflict_line(&regions, 0), Some(1));
    assert_eq!(prev_conflict_line(&regions, 6), Some(1));
    let (resolved_both, _) = resolve_conflict_at_line(conflicted, 1, ConflictChoice::Both).unwrap();
    assert_eq!(resolved_both, "top\nours\ntheirs\nbottom\n");

    let _ = (
        SidebarMode::SourceControl,
        FocusTarget::SidebarSourceControl,
    );
}

#[test]
fn integration_s5_file_ops_watcher_tree_filtering_recents_and_settings() {
    let dir = TempDirGuard::new("s5");
    let src_dir = dir.path.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(dir.path.join(".gitignore"), "ignored_dir/\n").unwrap();
    fs::create_dir_all(dir.path.join("ignored_dir")).unwrap();
    fs::write(dir.path.join("ignored_dir/gen.log"), "noise").unwrap();
    fs::write(dir.path.join(".hidden"), "secret").unwrap();
    let app_rs = src_dir.join("app.rs");
    fs::write(&app_rs, "fn main() {}\n").unwrap();

    // FileTree rich layout, gitignore modes, dotfiles, filter, git badges.
    let mut tree = FileTree::new(&dir.path);
    assert_eq!(tree.gitignore_mode(), GitIgnoreMode::Hide);
    assert!(!tree.rows().iter().any(|r| r.path.ends_with("ignored_dir")));
    assert_eq!(tree.cycle_gitignore_mode(), GitIgnoreMode::Dim);
    assert!(tree.rows().iter().any(|r| r.path.ends_with("ignored_dir")));
    assert!(tree.show_dotfiles());
    assert!(!tree.toggle_dotfiles());
    assert!(!tree.rows().iter().any(|r| r.path.ends_with(".hidden")));
    assert!(tree.toggle_dotfiles());
    assert!(tree.rows().iter().any(|r| r.path.ends_with(".hidden")));
    tree.set_filter_query("app");
    assert!(tree.rows().iter().any(|r| r.path.ends_with("app.rs")));
    tree.clear_filter();

    let mut statuses = HashMap::new();
    statuses.insert(normalize_path(&app_rs), GitFileStatusKind::Modified);
    let mut view = EditorView::default();
    view.resize(1280, 720, 1.0, 20);
    view.set_sidebar(true, 260.0);
    let metrics = view.metrics(20);
    let rich = SidebarLayout::compute_rich(
        &tree,
        &metrics,
        &SidebarRichOptions {
            active_file: Some(&app_rs),
            content_top_y_px: metrics.editor_top_y_px,
            show_file_icons: true,
            filter_active: true,
            git_statuses: Some(&statuses),
            drop_target_path: Some(&src_dir),
        },
    )
    .expect("rich sidebar");
    assert!(rich.filter_bar.is_some());
    assert!(matches!(
        rich.hit_test(
            rich.filter_bar.as_ref().unwrap().border_rect_px[0] + 4.0,
            rich.filter_bar.as_ref().unwrap().border_rect_px[1] + 4.0,
        ),
        Some(SidebarRichHitTarget::FilterBar)
    ));

    // FileOps CRUD + remap_open_buffers + find_buffers_under_path.
    let new_file = src_dir.join("helper.rs");
    create_file(&new_file).unwrap();
    let dup = duplicate_path(&new_file).unwrap();
    assert!(dup.is_file());
    let mut buffers = BufferManager::from_document(Document::open_file(&new_file).unwrap());
    let renamed = src_dir.join("helper2.rs");
    rename_path(&new_file, &renamed).unwrap();
    let remapped = remap_open_buffers(&mut buffers, &new_file, &renamed);
    assert_eq!(remapped.len(), 1);
    let moved = move_path(&renamed, &dir.path).unwrap();
    remap_open_buffers(&mut buffers, &renamed, &moved);
    assert_eq!(find_buffers_under_path(&buffers, &moved).len(), 1);
    delete_path(&dup).unwrap();
    assert!(!dup.exists());

    // FileWatcher self-write suppression vs external modify.
    let watcher = FileWatcher::new_manual();
    watcher.watch_file(&app_rs);
    watcher.begin_self_write(&app_rs);
    fs::write(&app_rs, "fn main() { /* self */ }\n").unwrap();
    watcher.record_self_write(&app_rs);
    let suppressed = watcher.poll_once();
    assert!(
        !suppressed
            .iter()
            .any(|e| matches!(e, FileWatchEvent::ModifiedOnDisk(_)))
    );

    // Recent Workspaces + PaletteState::RecentWorkspaces.
    let recents_path = dir.path.join("recent.json");
    let mut store = RecentWorkspacesStore::default();
    store.record_open(&dir.path);
    store.save_to_path(&recents_path).unwrap();
    let (loaded_store, _) = RecentWorkspacesStore::load_from_path(&recents_path);
    assert_eq!(loaded_store.entries().len(), 1);
    let mut palette = PaletteState::new();
    let entries: Vec<RecentWorkspaceEntry> = loaded_store.entries().to_vec();
    palette.set_recent_workspaces(entries);
    let mut ws_index = WorkspaceIndex::new(dir.path.clone());
    palette.open(PaletteMode::RecentWorkspaces, &mut ws_index);
    assert_eq!(palette.match_count(), 1);
    assert_eq!(
        palette.handle_enter(),
        PaletteAction::OpenRecentWorkspace(normalize_path(&dir.path))
    );

    // SettingsPageState + workspace trust locking + save_to_paths.
    let mut settings = SettingsPageState::new(
        lumen_core::LumenConfig::default(),
        Some(dir.path.clone()),
        false,
    );
    assert!(settings.set_scope(SettingsScope::Workspace));
    assert!(settings.is_setting_locked("terminal.shell"));
    assert!(settings.toggle_bool("editor.word_wrap").is_ok());
    let global_cfg = dir.path.join("global_config.toml");
    settings.set_scope(SettingsScope::Global);
    let saved_to = settings
        .save_to_paths(Some(&global_cfg), Some(&dir.path))
        .unwrap();
    assert!(saved_to.is_file());
    settings.select_category(Some(SettingsCategory::Editor));
    let sl = SettingsPageLayout::compute(&settings, [260.0, 28.0, 900.0, 600.0], 1.0).unwrap();
    assert_eq!(
        sl.hit_test(
            sl.save_button_rect_px[0] + 4.0,
            sl.save_button_rect_px[1] + 4.0,
        ),
        Some(SettingsHitTarget::SaveButton)
    );
}

#[test]
fn hard_exclusions_no_minimap_and_no_section6_features() {
    let forbidden_terms = [
        "minimap",
        "debugger",
        "dap_",
        "task_runner",
        "test_explorer",
        "vim_mode",
        "remote_dev",
        "plugin_system",
        "ai_completion",
    ];
    for cmd in builtin_commands() {
        let id = cmd.id.as_str().to_ascii_lowercase();
        let label = cmd.label.to_ascii_lowercase();
        for term in forbidden_terms {
            assert!(!id.contains(term), "forbidden command id: {id}");
            assert!(!label.contains(term), "forbidden command label: {label}");
        }
    }
    let cfg_toml = default_config_toml().to_ascii_lowercase();
    for term in forbidden_terms {
        assert!(!cfg_toml.contains(term), "forbidden config key: {term}");
    }

    let ui_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in fs::read_dir(&ui_src).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            let content = fs::read_to_string(&p).unwrap();
            for line in content.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                let lower = trimmed.to_ascii_lowercase();
                assert!(
                    !lower.contains("minimap"),
                    "unexpected minimap reference in {}: {trimmed}",
                    p.display()
                );
            }
        }
    }
}
