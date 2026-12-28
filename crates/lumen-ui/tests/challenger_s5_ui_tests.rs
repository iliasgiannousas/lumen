use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use lumen_core::file_ops::{
    create_dir, create_file, delete_path, duplicate_path, find_buffers_under_path,
    format_explorer_select_arg, move_path, remap_open_buffers, rename_path,
    reveal_in_os_file_manager, strip_windows_verbatim_prefix,
};
use lumen_core::file_tree::{FileTree, GitIgnoreMode};
use lumen_core::file_watcher::{FileWatchEvent, FileWatcher};
use lumen_core::folding::{FoldState, compute_tree_sitter_folds};
use lumen_core::git::GitFileStatusKind;
use lumen_core::git_diff::compute_hunks;
use lumen_core::git_scm::{GitFileEntry, GitStatusReport};
use lumen_core::recent_workspaces::{RECENT_WORKSPACES_FILENAME, RecentWorkspacesStore};
use lumen_core::semantic_tokens::{InlayHintItem, InlayHintKind};
use lumen_core::symbols_fallback::StickyScrollHeader;
use lumen_core::{
    BufferManager, Document, Language, LumenConfig, OutlineSymbol, SyntaxHighlighter, TabInfo,
    TabMeta, WhitespaceRenderMode, default_config_toml, load_config_from_path,
    load_merged_config_from_paths, save_config_to_path, workspace_config_path,
};
use lumen_lsp::{HierarchyItemInfo, LocationTarget, SignatureHelpInfo, SignatureInfo};
use lumen_ui::breadcrumbs::BreadcrumbsLayout;
use lumen_ui::confirm_modal::{ConfirmModalLayout, ConfirmModalState, PendingConfirmAction};
use lumen_ui::diff_view::{
    InlineHunkDiffLayout, InlineHunkDiffState, SideBySideDiffLayout, SideBySideDiffState,
};
use lumen_ui::editor_view::{EditorView, LINE_HEIGHT_LOGICAL, pane_with_top_insets};
use lumen_ui::hierarchy_popup::{HierarchyDirection, HierarchyKind, HierarchyPopupState};
use lumen_ui::palette::{PaletteMode, PaletteState};
use lumen_ui::path_input::{PathInputLayout, PathInputMode, PathInputState};
use lumen_ui::peek_widget::{PeekMode, PeekTargetItem, PeekWidgetState};
use lumen_ui::problems_panel::{BottomPanelTab, ProblemsPanelState};
use lumen_ui::project_search_ui::{SidebarMode, SidebarModeSwitcherLayoutV2};
use lumen_ui::recent_workspaces_ui::RecentWorkspacesState;
use lumen_ui::scm_panel::{SourceControlPanelLayout, SourceControlPanelState};
use lumen_ui::search_overlay::SearchOverlayState;
use lumen_ui::settings_panel::{SettingsPageLayout, SettingsPageState, SettingsScope};
use lumen_ui::sidebar::{SidebarLayout, SidebarRichOptions};
use lumen_ui::signature_help::SignatureHelpState;
use lumen_ui::sticky_scroll::StickyScrollLayout;
use lumen_ui::tabs::TabBarLayout;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_ch3_{prefix}_{pid}_{id}"));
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

#[cfg(unix)]
fn create_symlink_file(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink file");
}

#[cfg(unix)]
fn create_symlink_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("symlink dir");
}

#[test]
fn s5_file_ops_overwrite_symlink_and_move_guards() {
    let dir = TempDirGuard::new("file_ops_guards");
    let root = &dir.path;

    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    fs::write(&file_a, "alpha").unwrap();
    fs::write(&file_b, "beta").unwrap();

    // Overwrite guards: create_file / create_dir / rename_path / move_path refuse existing targets.
    assert_eq!(
        create_file(&file_a).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        create_dir(&file_a).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        rename_path(&file_a, &file_b).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(&file_b).unwrap(), "beta");

    // Creating a file whose parent is an existing regular file fails cleanly.
    assert_eq!(
        create_file(&file_a.join("child.txt")).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );

    // Sibling prefix directory move is allowed (`pkg` -> `pkg_extra`), while move-into-self is rejected.
    let pkg = root.join("pkg");
    let pkg_sub = pkg.join("sub");
    let pkg_extra = root.join("pkg_extra");
    fs::create_dir_all(&pkg_sub).unwrap();
    fs::create_dir_all(&pkg_extra).unwrap();
    assert_eq!(
        move_path(&pkg, &pkg_sub).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(
        move_path(&pkg, &pkg).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    let moved_pkg = move_path(&pkg, &pkg_extra).unwrap();
    assert_eq!(moved_pkg, pkg_extra.join("pkg"));
    assert!(moved_pkg.join("sub").is_dir());

    // Duplicate & remap_open_buffers preserve component boundaries.
    let pkg2 = root.join("pkg_extra_other");
    fs::create_dir_all(&pkg2).unwrap();
    let in_moved = moved_pkg.join("sub").join("mod.txt");
    let in_other = pkg2.join("stay.txt");
    fs::write(&in_moved, "fn m() {}\n").unwrap();
    fs::write(&in_other, "stay\n").unwrap();
    let mut buffers = BufferManager::from_document(Document::open_file(&in_moved).unwrap());
    let id_moved = buffers.buffer_ids()[0];
    let id_other = buffers.open_or_focus(&in_other).unwrap();
    buffers.get_mut(id_moved).unwrap().insert_str("// dirty\n");

    let renamed_dir = pkg_extra.join("pkg_renamed");
    rename_path(&moved_pkg, &renamed_dir).unwrap();
    let remapped = remap_open_buffers(&mut buffers, &moved_pkg, &renamed_dir);
    assert_eq!(remapped.len(), 1);
    assert_eq!(
        buffers.get(id_moved).unwrap().path(),
        Some(renamed_dir.join("sub").join("mod.txt").as_path())
    );
    assert!(buffers.get(id_moved).unwrap().is_dirty());
    assert_eq!(
        buffers.get(id_other).unwrap().path(),
        Some(in_other.as_path())
    );
    assert_eq!(
        find_buffers_under_path(&buffers, &renamed_dir),
        vec![id_moved]
    );

    #[cfg(unix)]
    {
        // Dangling symlink must NOT be overwritten by create_file / create_dir / rename_path.
        let dangling = root.join("dangling_link");
        create_symlink_file(&root.join("does_not_exist"), &dangling);
        assert_eq!(
            create_file(&dangling).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            create_dir(&dangling).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            rename_path(&file_a, &dangling).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        delete_path(&dangling).unwrap();
        assert!(fs::symlink_metadata(&dangling).is_err());

        // Deleting a symlink to a directory must NOT delete target directory contents.
        let target_dir = root.join("preserved_dir");
        let target_file = target_dir.join("precious.txt");
        fs::create_dir_all(&target_dir).unwrap();
        fs::write(&target_file, "keep me").unwrap();
        let dir_link = root.join("dir_link");
        create_symlink_dir(&target_dir, &dir_link);
        delete_path(&dir_link).unwrap();
        assert!(fs::symlink_metadata(&dir_link).is_err());
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep me");

        // Moving a directory via a symlink dest_dir pointing inside src must fail without data loss.
        let src_dir = root.join("src_dir");
        let inner_sub = src_dir.join("inner");
        let inner_file = inner_sub.join("data.txt");
        fs::create_dir_all(&inner_sub).unwrap();
        fs::write(&inner_file, "important").unwrap();
        let link_to_inner = root.join("link_to_inner");
        create_symlink_dir(&inner_sub, &link_to_inner);
        assert!(move_path(&src_dir, &link_to_inner).is_err());
        assert_eq!(fs::read_to_string(&inner_file).unwrap(), "important");
    }

    // Verbatim prefix stripping and reveal error checks.
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\C:\work\a.rs"),
        r"C:\work\a.rs"
    );
    assert_eq!(
        format_explorer_select_arg(Path::new(r"\\?\UNC\srv\share\a.rs")),
        r"/select,\\srv\share\a.rs"
    );
    assert_eq!(
        reveal_in_os_file_manager(Path::new("")).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );
    let dup = duplicate_path(&file_a).unwrap();
    assert!(dup.is_file());
    delete_path(&dup).unwrap();
    assert!(!dup.exists());
}

#[test]
fn s5_file_watcher_rapid_self_write_external_write_and_delete() {
    let dir = TempDirGuard::new("watcher_edges");
    let file = dir.path.join("watched.rs");
    fs::write(&file, "v0\n").unwrap();

    let watcher = FileWatcher::new_manual();
    watcher.watch_file(&file);
    watcher.watch_workspace_root(&dir.path);
    assert!(watcher.poll_once().is_empty());

    // Poll occurring between begin_self_write and record_self_write must still be suppressed.
    watcher.begin_self_write(&file);
    fs::write(&file, "v1_mid_save\n").unwrap();
    let mid_events = watcher.poll_once();
    assert!(
        !mid_events
            .iter()
            .any(|e| matches!(e, FileWatchEvent::ModifiedOnDisk(_))),
        "pending self-write should suppress ModifiedOnDisk: {mid_events:?}"
    );
    watcher.record_self_write(&file);
    assert!(
        !watcher
            .poll_once()
            .iter()
            .any(|e| matches!(e, FileWatchEvent::ModifiedOnDisk(_)))
    );

    // Rapid consecutive self-writes with changing lengths and mtimes stay suppressed.
    for i in 0..5 {
        watcher.begin_self_write(&file);
        let payload = format!("rapid_self_write_{i}_{}", "x".repeat(i * 7 + 1));
        fs::write(&file, payload).unwrap();
        watcher.record_self_write(&file);
        let evs = watcher.poll_once();
        assert!(
            !evs.iter()
                .any(|e| matches!(e, FileWatchEvent::ModifiedOnDisk(_))),
            "rapid self-write #{i} leaked ModifiedOnDisk: {evs:?}"
        );
    }

    // External write with distinct length triggers ModifiedOnDisk.
    std::thread::sleep(Duration::from_millis(15));
    fs::write(&file, "external_modification_payload_longer_than_before\n").unwrap();
    let ext_evs = watcher.poll_once();
    assert!(
        ext_evs.contains(&FileWatchEvent::ModifiedOnDisk(file.clone())),
        "expected ModifiedOnDisk on external write, got {ext_evs:?}"
    );

    // Disabled watcher emits nothing; re-enabled detects subsequent external delete + recreate.
    watcher.set_enabled(false);
    assert!(!watcher.is_enabled());
    fs::remove_file(&file).unwrap();
    assert!(watcher.poll_once().is_empty());

    watcher.set_enabled(true);
    let del_evs = watcher.poll_once();
    assert!(del_evs.contains(&FileWatchEvent::DeletedOnDisk(file.clone())));
    assert!(del_evs.contains(&FileWatchEvent::WorkspaceTreeChanged(dir.path.clone())));

    // Recreate on disk after DeletedOnDisk triggers ModifiedOnDisk.
    fs::write(&file, "recreated\n").unwrap();
    let rec_evs = watcher.poll_once();
    assert!(rec_evs.contains(&FileWatchEvent::ModifiedOnDisk(file.clone())));

    // Self-delete suppression.
    watcher.record_self_delete(&file);
    fs::remove_file(&file).unwrap();
    let self_del_evs = watcher.poll_once();
    assert!(
        !self_del_evs
            .iter()
            .any(|e| matches!(e, FileWatchEvent::DeletedOnDisk(_))),
        "record_self_delete should suppress DeletedOnDisk: {self_del_evs:?}"
    );

    // Explicit stat suppression with old mtime does not suppress newer external write.
    fs::write(&file, "new_content_abc").unwrap();
    let old_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    watcher.record_self_write_stat(&file, old_time, 15);
    let mismatch_evs = watcher.poll_once();
    assert!(mismatch_evs.contains(&FileWatchEvent::ModifiedOnDisk(file)));
}

#[test]
fn s5_file_tree_gitignore_negation_and_fuzzy_filter() {
    let dir = TempDirGuard::new("tree_gitignore_neg");
    let root = &dir.path;
    fs::write(root.join(".gitignore"), "*.log\n!important.log\nbuild/\n").unwrap();
    fs::write(root.join("debug.log"), "noise").unwrap();
    fs::write(root.join("important.log"), "keep me").unwrap();
    fs::write(root.join(".env"), "SECRET=1").unwrap();
    fs::write(root.join(".hidden"), "dot").unwrap();
    fs::create_dir_all(root.join("build")).unwrap();
    fs::write(root.join("build/out.o"), "obj").unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("sub/.gitignore"), "!sub_keep.log\nlocal.tmp\n").unwrap();
    fs::write(root.join("sub/sub_noise.log"), "noise").unwrap();
    fs::write(root.join("sub/sub_keep.log"), "keep").unwrap();
    fs::write(root.join("sub/local.tmp"), "tmp").unwrap();

    let mut tree = FileTree::new(root);
    assert_eq!(tree.gitignore_mode(), GitIgnoreMode::Hide);

    // Top-level negation `!important.log` is visible and not ignored.
    let names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert!(names.contains(&"important.log"));
    assert!(!names.contains(&"debug.log"));
    assert!(!names.contains(&"build"));
    let imp_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "important.log")
        .unwrap();
    assert!(!tree.row_meta(imp_idx).unwrap().is_ignored);

    // Expand `sub` and verify child `.gitignore` negation (`!sub_keep.log`) + `local.tmp`.
    let sub_idx = tree.rows().iter().position(|r| r.name == "sub").unwrap();
    assert!(tree.expand(sub_idx));
    let sub_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert!(sub_names.contains(&"sub_keep.log"));
    assert!(!sub_names.contains(&"sub_noise.log"));
    assert!(!sub_names.contains(&"local.tmp"));

    // Dim mode flags ignored rows while keeping whitelisted negated files un-ignored.
    tree.set_gitignore_mode(GitIgnoreMode::Dim);
    let dbg_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "debug.log")
        .unwrap();
    let imp_dim_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "important.log")
        .unwrap();
    assert!(tree.row_meta(dbg_idx).unwrap().is_ignored);
    assert!(!tree.row_meta(imp_dim_idx).unwrap().is_ignored);
    assert_eq!(tree.rows().len(), tree.rows_meta().len());

    // Fuzzy filter in Hide mode finds whitelisted `important.log` and `sub_keep.log`,
    // while keeping `debug.log` and `sub_noise.log` hidden.
    tree.set_gitignore_mode(GitIgnoreMode::Hide);
    tree.set_filter_query("log");
    let filtered: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert!(filtered.contains(&"important.log"));
    assert!(filtered.contains(&"sub_keep.log"));
    assert!(!filtered.contains(&"debug.log"));
    assert!(!filtered.contains(&"sub_noise.log"));
    assert_eq!(tree.rows().len(), tree.rows_meta().len());

    // Hiding dotfiles excludes `.gitignore`, `.env`, `.hidden` even while filter is active.
    tree.set_filter_query("env");
    assert!(tree.rows().iter().any(|r| r.name == ".env"));
    assert!(!tree.toggle_dotfiles());
    assert!(!tree.rows().iter().any(|r| r.name == ".env"));
    tree.clear_filter();
}

#[test]
fn s5_recent_workspaces_corrupt_json_recovery_and_dedup() {
    let dir = TempDirGuard::new("recent_corrupt");
    let store_path = dir.path.join(RECENT_WORKSPACES_FILENAME);

    let corrupt_payloads = [
        "",
        "{not valid json",
        "{\"version\": 1, \"entries\": [",
        "[1, 2]",
        "\"just a string\"",
        "{\"entries\": \"not_an_array\"}",
        "\0\0\0",
    ];
    for (idx, payload) in corrupt_payloads.iter().enumerate() {
        fs::write(&store_path, payload).unwrap();
        let (store, warn) = RecentWorkspacesStore::load_from_path(&store_path);
        assert!(
            store.is_empty(),
            "corrupt payload #{idx} should yield empty store"
        );
        assert!(
            warn.is_some(),
            "corrupt payload #{idx} should produce recovery warning"
        );
    }

    // Empty JSON array `[]` recovers safely to empty store without panic.
    fs::write(&store_path, "[]").unwrap();
    let (arr_store, _) = RecentWorkspacesStore::load_from_path(&store_path);
    assert!(arr_store.is_empty());

    // Directory at store path fails read cleanly without panicking.
    let dir_as_file = dir.path.join("dir_as_store");
    fs::create_dir_all(&dir_as_file).unwrap();
    let (store, warn) = RecentWorkspacesStore::load_from_path(&dir_as_file);
    assert!(store.is_empty());
    assert!(warn.is_some());

    // Partial/dirty valid JSON: empty path skipped, empty name inferred, duplicates merged.
    let ws1 = dir.path.join("alpha");
    fs::create_dir_all(&ws1).unwrap();
    let ws1_json = ws1.display().to_string().replace('\\', "\\\\");
    let dirty_json = format!(
        r#"{{
            "version": 99,
            "entries": [
                {{"path": "", "name": "skip", "pinned": false, "last_opened_unix_ms": 10}},
                {{"path": "{ws1_json}", "name": "", "pinned": false, "last_opened_unix_ms": 100}},
                {{"path": "{ws1_json}/.", "name": "alpha", "pinned": true, "last_opened_unix_ms": 250}}
            ]
        }}"#
    );
    fs::write(&store_path, dirty_json).unwrap();
    let (recovered, warn) = RecentWorkspacesStore::load_from_path(&store_path);
    assert!(warn.is_none(), "unexpected warning: {warn:?}");
    assert_eq!(recovered.len(), 1);
    assert!(recovered.entries()[0].pinned);
    assert_eq!(recovered.entries()[0].last_opened_unix_ms, 250);
    assert_eq!(recovered.entries()[0].name, "alpha");

    // max_unpinned trims unpinned while retaining pinned entries.
    let mut bounded = RecentWorkspacesStore::with_max_entries(2);
    let p_ws = dir.path.join("pinned_ws");
    fs::create_dir_all(&p_ws).unwrap();
    bounded.record_open(&p_ws);
    bounded.set_pinned(&p_ws, true);
    for i in 0..4 {
        let u = dir.path.join(format!("unpinned_{i}"));
        fs::create_dir_all(&u).unwrap();
        bounded.record_open(&u);
    }
    assert_eq!(bounded.len(), 3);
    assert!(bounded.entries()[0].pinned);
}

#[test]
fn s5_settings_toml_roundtrip_and_invalid_value_clamping() {
    let dir = TempDirGuard::new("settings_toml");
    let cfg_path = dir.path.join("config.toml");
    let default_cfg_path = dir.path.join("default.toml");

    // default_config_toml() roundtrips 1:1 with LumenConfig::default().
    fs::write(&default_cfg_path, default_config_toml()).unwrap();
    let (parsed_default, default_warn) = load_config_from_path(&default_cfg_path);
    assert!(default_warn.is_none());
    assert_eq!(parsed_default, LumenConfig::default());

    // Out-of-bounds, NaN, Inf, and unknown enum values in TOML are clamped/sanitized cleanly.
    let invalid_toml = r#"
[editor]
font_size = -12.0
line_height = nan
tab_size = 999
format_timeout_ms = 999999
rulers = [0, 80, 9999, 120]
default_line_ending = "MAC_CLASSIC"

[ui]
sidebar_width = 10.0
sticky_scroll_max_lines = 42
gitignore_mode = "bogus"

[lsp]
rust_analyzer_path = "   "
hover_delay_ms = 999999
max_completion_items = 0

[search]
max_results = 0

[terminal]
height = inf
scrollback_lines = 5
font_size = 500.0
line_height = -1.0
"#;
    fs::write(&cfg_path, invalid_toml).unwrap();
    let (clamped, warn) = load_config_from_path(&cfg_path);
    assert!(
        warn.is_none(),
        "valid TOML types should sanitize cleanly: {warn:?}"
    );
    assert_eq!(clamped.editor.font_size, 18.0);
    assert_eq!(clamped.editor.line_height, 26.0);
    assert_eq!(clamped.editor.tab_size, 16);
    assert_eq!(clamped.editor.format_timeout_ms, 60_000);
    assert_eq!(clamped.editor.rulers, vec![80, 120]);
    assert_eq!(clamped.editor.default_line_ending, "auto");
    assert_eq!(clamped.ui.sidebar_width, 160.0);
    assert_eq!(clamped.ui.sticky_scroll_max_lines, 10);
    assert_eq!(clamped.ui.gitignore_mode, "dim");
    assert_eq!(clamped.lsp.rust_analyzer_path, "rust-analyzer");
    assert_eq!(clamped.lsp.hover_delay_ms, 10_000);
    assert_eq!(clamped.lsp.max_completion_items, 1);
    assert_eq!(clamped.search.max_results, 1);
    assert_eq!(clamped.terminal.height, 220.0);
    assert_eq!(clamped.terminal.scrollback_lines, 100);
    assert_eq!(clamped.terminal.font_size, 48.0);
    assert_eq!(clamped.terminal.line_height, 20.0);

    // Save sanitized config and reload -> exact roundtrip.
    save_config_to_path(&clamped, &cfg_path).unwrap();
    let (reloaded, warn2) = load_config_from_path(&cfg_path);
    assert!(warn2.is_none());
    assert_eq!(reloaded, clamped);

    // SettingsPageState clamps invalid strings & rejects non-finite / invalid enums / bad hex.
    let mut state = SettingsPageState::new(LumenConfig::default(), None, false);
    state.set_value_from_str("editor.tab_size", "0").unwrap();
    assert_eq!(state.config().editor.tab_size, 1);
    state.set_value_from_str("editor.tab_size", "99").unwrap();
    assert_eq!(state.config().editor.tab_size, 16);
    state
        .set_value_from_str("editor.rulers", "0, 80, 600, 120")
        .unwrap();
    assert_eq!(state.config().editor.rulers, vec![80, 120]);
    state
        .set_value_from_str("editor.render_whitespace", "all")
        .unwrap();
    assert_eq!(
        state.config().editor.render_whitespace,
        WhitespaceRenderMode::All
    );
    assert!(state.set_value_from_str("editor.font_size", "NaN").is_err());
    assert!(state.set_value_from_str("editor.font_size", "inf").is_err());
    assert!(state.set_value_from_str("theme.accent", "#GGGGGG").is_err());
    assert!(
        state
            .set_value_from_str("theme.preset", "no-such-theme")
            .is_err()
    );
}

#[test]
fn s5_settings_workspace_save_preserves_existing_workspace_overrides() {
    let dir = TempDirGuard::new("settings_ws_preserve");
    let global_cfg = dir.path.join("global.toml");
    let ws_root = dir.path.join("ws");
    fs::create_dir_all(ws_root.join(".lumen")).unwrap();

    // Workspace already overrides editor.tab_size = 2.
    let ws_cfg = workspace_config_path(&ws_root);
    fs::write(&ws_cfg, "[editor]\ntab_size = 2\n").unwrap();

    let merged = load_merged_config_from_paths(Some(&global_cfg), Some(&ws_root), false);
    assert_eq!(merged.config.editor.tab_size, 2);

    // User opens GUI Settings, switches to Workspace scope, changes another setting, and saves.
    let mut state = SettingsPageState::new(merged.config, Some(ws_root.clone()), false);
    assert!(state.set_scope(SettingsScope::Workspace));
    state.toggle_bool("editor.word_wrap").unwrap();
    state
        .save_to_paths(Some(&global_cfg), Some(&ws_root))
        .unwrap();

    // Reloading merged config must keep BOTH the previous override (tab_size = 2) and the new one.
    let after = load_merged_config_from_paths(Some(&global_cfg), Some(&ws_root), false);
    assert!(after.config.editor.word_wrap);
    assert_eq!(
        after.config.editor.tab_size, 2,
        "saving a new workspace setting wiped existing workspace override `editor.tab_size = 2`"
    );
}

#[test]
fn ui_tiny_viewport_320x200_and_2x_hidpi_bounds_and_switcher_v2() {
    // 1) SidebarModeSwitcherLayoutV2 at 192px and 240px (1.0x and 2.0x)
    for width_logical in [192.0f32, 240.0] {
        for scale in [1.0f64, 2.0] {
            let vp_w = (width_logical as f64 * scale * 2.0).round() as u32;
            let mut view = EditorView::new(vp_w.max(320), 400, scale);
            view.set_sidebar(true, width_logical);
            let m = view.metrics(100);
            let sw = SidebarModeSwitcherLayoutV2::compute(&m, SidebarMode::SourceControl)
                .expect("switcher v2");
            assert!(sw.bar_rect_px[2] > 0.0 && sw.bar_rect_px[3] > 0.0);
            for i in 0..5 {
                let r = sw.tab_rects_px[i];
                assert!(
                    r[2] > 0.0 && r[3] > 0.0,
                    "tab {i} negative/zero size: {r:?}"
                );
                assert!(
                    r[0] >= sw.bar_rect_px[0] - 0.01
                        && r[0] + r[2] <= sw.bar_rect_px[0] + sw.bar_rect_px[2] + 0.01
                );
                let b = sw.tab_bounds_px[i];
                assert!(b[2] >= b[0] && b[3] >= b[1]);
                if i + 1 < 5 {
                    let next = sw.tab_rects_px[i + 1];
                    assert!(
                        r[0] + r[2] <= next[0] + 0.01,
                        "tabs {i} and {} overlapped at width={width_logical}, scale={scale}: {r:?} vs {next:?}",
                        i + 1
                    );
                }
                let cx = r[0] + r[2] * 0.5;
                let cy = r[1] + r[3] * 0.5;
                assert_eq!(sw.hit_test(cx, cy), Some(sw.tab_modes[i]));
            }
        }
    }

    // 2) Sweep all pure widget layouts at 320x200 (1.0x and 2.0x) and 640x400 (2.0x)
    let dir = TempDirGuard::new("ui_tiny_sweep");
    let file_a = dir.path.join("main.rs");
    fs::write(&file_a, "fn main() {\n    let x = 1;\n}\n").unwrap();
    let tree = FileTree::new(&dir.path);

    let viewports = [(320u32, 200u32, 1.0f64), (320, 200, 2.0), (640, 400, 2.0)];
    for (w, h, scale) in viewports {
        let sf = scale as f32;
        let mut view = EditorView::new(w, h, scale);
        view.set_sidebar(true, 192.0);
        view.set_terminal(true, 120.0);
        let m = view.metrics(40);
        assert!(m.screen_w_px > 0.0 && m.screen_h_px > 0.0);
        assert!(m.panes[0].editor[2] >= 0.0 && m.panes[0].editor[3] >= 0.0);

        let _ = SidebarLayout::compute_rich(
            &tree,
            &m,
            &SidebarRichOptions {
                active_file: Some(&file_a),
                content_top_y_px: m.editor_top_y_px + 24.0 * sf,
                show_file_icons: true,
                filter_active: true,
                git_statuses: None,
                drop_target_path: None,
            },
        );

        let tabs = [
            TabMeta {
                info: TabInfo {
                    index: 0,
                    tab_id: 1,
                    file_name: "main.rs".to_string(),
                    is_dirty: true,
                    is_active: true,
                },
                path: Some(file_a.clone()),
                is_pinned: true,
                is_preview: false,
            },
            TabMeta {
                info: TabInfo {
                    index: 1,
                    tab_id: 2,
                    file_name: "very_long_module_file_name.rs".to_string(),
                    is_dirty: false,
                    is_active: false,
                },
                path: None,
                is_pinned: false,
                is_preview: true,
            },
        ];
        let tab_layout = TabBarLayout::compute_meta_in_rect(&tabs, m.panes[0].tab_bar, sf, true);
        for item in &tab_layout.items {
            assert!(item.rect_px[2] >= 0.0 && item.rect_px[3] >= 0.0);
            assert!(item.bounds_px[2] >= item.bounds_px[0]);
            assert!(item.bounds_px[3] >= item.bounds_px[1]);
        }

        let sym = OutlineSymbol {
            name: "main".to_string(),
            container_name: String::new(),
            kind_tag: "fn".to_string(),
            kind_group: "function".to_string(),
            line: 0,
            utf16_col: 0,
            end_line: 2,
            end_utf16_col: 1,
            depth: 0,
        };
        if let Some(bc) = BreadcrumbsLayout::compute(
            [0.0, 0.0, w as f32, 22.0 * sf],
            Some(&file_a),
            Some(&dir.path),
            &[&sym],
            sf,
        ) {
            for seg in &bc.segments {
                assert!(seg.rect_px[2] >= 0.0 && seg.bounds_px[2] >= seg.bounds_px[0]);
            }
        }

        let headers = [StickyScrollHeader {
            line: 0,
            end_line: 2,
            depth: 0,
            name: "main".to_string(),
            kind_tag: "fn".to_string(),
            kind_group: "function".to_string(),
            display_text: "fn main() {".to_string(),
        }];
        if let Some(ss) =
            StickyScrollLayout::compute_for_pane(&m.panes[0], &headers, LINE_HEIGHT_LOGICAL, sf)
        {
            assert!(ss.panel_rect_px[2] >= 0.0 && ss.panel_rect_px[3] >= 0.0);
        }

        let doc = Document::from_text("fn main() {}\n");
        let mut so = SearchOverlayState::new();
        so.open(&doc);
        so.set_replace_mode(true);
        let sl = so.layout(&m).expect("search overlay layout");
        assert!(sl.panel_rect_px[2] > 0.0 && sl.panel_rect_px[3] > 0.0);
        assert!(sl.input_rect_px[2] >= 0.0);

        let mut pal = PaletteState::new();
        let mut idx = lumen_core::WorkspaceIndex::new(dir.path.clone());
        pal.open(PaletteMode::Commands, &mut idx);
        let pl = pal.layout(w as f32, h as f32, sf).expect("palette layout");
        assert!(pl.panel_rect_px[2] > 0.0 && pl.panel_rect_px[3] > 0.0);

        let mut rw = RecentWorkspacesState::new();
        rw.open(Vec::new());
        let rwl = rw.layout(w as f32, h as f32, sf).expect("rw layout");
        assert!(rwl.panel_rect_px[2] > 0.0 && rwl.panel_rect_px[3] > 0.0);

        let settings =
            SettingsPageState::new(LumenConfig::default(), Some(dir.path.clone()), false);
        let set_l = SettingsPageLayout::compute(&settings, [0.0, 0.0, w as f32, h as f32], sf)
            .expect("settings layout");
        assert!(set_l.list_rect_px[2] > 0.0 && set_l.list_rect_px[3] >= 0.0);
        for row in &set_l.rows {
            assert!(row.row_rect_px[2] >= 0.0 && row.control_rect_px[2] >= 0.0);
        }

        let mut scm = SourceControlPanelState::new();
        scm.set_report(Some(GitStatusReport {
            repo_root: dir.path.clone(),
            branch: Some("main".to_string()),
            head_oid: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            has_commits: true,
            staged: Vec::new(),
            changes: vec![GitFileEntry {
                path: "main.rs".to_string(),
                orig_path: None,
                kind: GitFileStatusKind::Modified,
                index_status: ' ',
                worktree_status: 'M',
                staged: false,
                unstaged: true,
            }],
            untracked: Vec::new(),
            conflicted: Vec::new(),
        }));
        if let Some(scm_l) =
            SourceControlPanelLayout::compute_below_y(&scm, &m, m.editor_top_y_px, true)
        {
            assert!(scm_l.panel_rect_px[2] >= 0.0 && scm_l.panel_rect_px[3] >= 0.0);
        }

        let hunks = compute_hunks("a\n", "b\n", 1);
        let mut ih = InlineHunkDiffState::default();
        ih.open(1, Some(file_a.clone()), None, false, 0, hunks);
        let _ = InlineHunkDiffLayout::compute(&ih, &m.panes[0], 0.0, sf);

        let sbs = SideBySideDiffState::from_texts(None, "a.rs", "HEAD", "a\n", "WT", "b\n");
        let sbs_l = SideBySideDiffLayout::compute(&sbs, [0.0, 0.0, w as f32, h as f32], sf)
            .expect("sbs layout");
        assert!(sbs_l.left_bounds_px[2] >= sbs_l.left_bounds_px[0]);
        assert!(sbs_l.right_bounds_px[2] >= sbs_l.right_bounds_px[0]);

        let mut probs = ProblemsPanelState::new();
        probs.active_tab = BottomPanelTab::Problems;
        let prob_l = probs.layout([0.0, 0.0, w as f32, h as f32], sf);
        assert!(prob_l.panel_rect_px[2] >= 0.0 && prob_l.list_rect_px[3] >= 0.0);

        let mut sig = SignatureHelpState::new();
        sig.open(
            1,
            lumen_core::BufferId(1),
            0,
            (0, 0),
            SignatureHelpInfo {
                signatures: vec![SignatureInfo {
                    label: "fn foo(a: i32, b: &str)".to_string(),
                    documentation: Some("doc".to_string()),
                    parameters: Vec::new(),
                    active_parameter: Some(0),
                }],
                active_signature: Some(0),
                active_parameter: Some(0),
            },
        );
        let sig_l = sig.layout([10.0, 40.0, 2.0, 20.0], [0.0, 0.0, w as f32, h as f32], sf);
        assert!(sig_l.panel_rect_px[2] > 0.0 && sig_l.panel_rect_px[3] > 0.0);

        let mut hier = HierarchyPopupState::new();
        hier.open_with_roots(
            HierarchyKind::Call,
            HierarchyDirection::IncomingOrSupertypes,
            vec![HierarchyItemInfo {
                name: "main".to_string(),
                kind_tag: "fn",
                detail: None,
                target: LocationTarget {
                    path: file_a.clone(),
                    line: 0,
                    col: 0,
                },
                selection_line: 0,
                selection_col_utf16: 0,
                children: Vec::new(),
            }],
        );
        let hier_l = hier.layout([0.0, 0.0, w as f32, h as f32], sf);
        assert!(hier_l.panel_rect_px[2] > 0.0 && hier_l.panel_rect_px[3] > 0.0);

        let pi = PathInputState::new(PathInputMode::OpenFolder, String::new(), dir.path.clone());
        let pi_l = PathInputLayout::compute(w as f32, h as f32, sf);
        assert!(pi_l.panel_rect_px[2] > 0.0 && !pi.value.contains('\0'));

        let cm = ConfirmModalState::new(
            PendingConfirmAction::CloseTab(lumen_core::BufferId(1)),
            "Close?".to_string(),
            Vec::new(),
        );
        let cm_l = ConfirmModalLayout::compute(w as f32, h as f32, sf, cm.display_lines().len());
        assert!(cm_l.panel_rect_px[2] > 0.0 && cm_l.panel_rect_px[3] > 0.0);
    }
}

#[test]
fn ui_peek_widget_narrow_split_pane_does_not_panic() {
    let mut peek = PeekWidgetState::new();
    peek.open(
        PeekMode::References,
        0,
        0,
        vec![PeekTargetItem {
            target: LocationTarget {
                path: PathBuf::from("a.rs"),
                line: 0,
                col: 0,
            },
            label: "a.rs:1".to_string(),
            preview_lines: vec!["fn a() {}".to_string()],
            preview_start_line: 0,
        }],
    );

    // Narrow split panes where card_w == 120.0 * scale (136px @ 1.0x, 272px @ 2.0x)
    // previously panicked with `clamp(60.0 * scale, (card_w - divider_w) * 0.5)` because min > max.
    for (pane_w, scale) in [(136.0f32, 1.0f32), (272.0, 2.0), (120.0, 1.0)] {
        let layout = peek.layout([10.0, 20.0, 2.0, 20.0], [0.0, 0.0, pane_w, 200.0], scale);
        assert!(layout.card_rect_px[2] > 0.0);
        assert!(layout.preview_rect_px[2] >= 0.0);
        assert!(layout.list_rect_px[2] >= 0.0);
    }
}

#[test]
fn ui_editor_view_folded_and_inlay_hint_pixel_roundtrip() {
    let src = "\
fn main() {
    let a = 1;
    let b = 2;
    let c = 3;
}
fn target() {
    let result = compute(10, 20);
}
";
    let doc = Document::from_text_with_language(src, Language::Rust);
    let mut folds = FoldState::default();
    folds.set_ranges(compute_tree_sitter_folds(&doc));
    assert!(folds.toggle_fold_at(0)); // folds lines 1..=4 inside `main`
    let fold_map = folds.visual_line_map(doc.len_lines());
    assert_eq!(fold_map.doc_to_visual(0), Some(0));
    assert_eq!(fold_map.doc_to_visual(5), Some(1));
    assert_eq!(fold_map.doc_to_visual(6), Some(2));

    let hints = vec![
        InlayHintItem {
            line: 6,
            col_utf16: 14, // after `result` -> `: i32 `
            label: ": i32".to_string(),
            kind: InlayHintKind::Type,
            padding_left: false,
            padding_right: true,
        },
        InlayHintItem {
            line: 6,
            col_utf16: 25, // before `10` -> `x: `
            label: "x".to_string(),
            kind: InlayHintKind::Parameter,
            padding_left: false,
            padding_right: true,
        },
    ];

    for scale in [1.0f64, 2.0] {
        let view = EditorView::new(1280, 720, scale);
        let raw_pane = view.metrics(doc.len_lines()).panes[0];
        let insets = pane_with_top_insets(raw_pane, 22.0 * scale as f32, 20.0 * scale as f32);
        let pane = insets.content_pane;
        let cell_w = view.mono_cell_width_logical();
        let line_h_px = view.line_height_logical() * scale as f32;
        let scroll_y = 0.0f32;

        let line6_len = doc.line_len_chars(6);
        for (scroll_x, min_col) in [(0.0f32, 0usize), (16.0f32, 3usize)] {
            for col in min_col..=line6_len {
                let adv = col as f32 * cell_w;
                let caret = view
                    .caret_rect_px_in_pane_scrolled_ex(
                        scroll_y,
                        scroll_x,
                        &pane,
                        6,
                        col,
                        adv,
                        2.0,
                        Some(&fold_map),
                        &hints,
                    )
                    .expect("caret visible");
                let (hit_line, hit_col) = view.pixel_to_line_col_in_pane_ex(
                    &pane,
                    scroll_y,
                    scroll_x,
                    &doc,
                    caret[0] as f64,
                    (caret[1] + line_h_px * 0.5) as f64,
                    Some(&fold_map),
                    &hints,
                );
                assert_eq!(
                    (hit_line, hit_col),
                    (6, col),
                    "roundtrip failed at scale={scale}, scroll_x={scroll_x}, col={col}"
                );
            }
        }
    }
}

#[test]
fn ui_editor_view_inlay_hint_non_bmp_utf16_matches_rendered_spans() {
    let line_text = "let 🦀 = 1;\n";
    let doc = Document::from_text_with_language(line_text, Language::Rust);
    let mut highlighter = SyntaxHighlighter::new();
    // `let ` = 4 UTF-16 units, `🦀` = 2 UTF-16 units => col_utf16 = 6 is right after `🦀` (char col 5).
    let hints = vec![InlayHintItem {
        line: 0,
        col_utf16: 6,
        label: ": Crab".to_string(),
        kind: InlayHintKind::Type,
        padding_left: false,
        padding_right: true,
    }];
    let (_gutter, _body, _spans, rendered) = lumen_ui::editor_view::build_visible_rich_spans_ex(
        &doc,
        &[0],
        &mut highlighter,
        &[],
        &hints,
        256,
    );
    assert_eq!(rendered.len(), 1);
    assert_eq!(rendered[0].visual_col_start, 5);
    let rendered_end = rendered[0].visual_col_end; // 5 + 7 (": Crab ") = 12

    // Doc col 6 (`=`) is immediately after the space following `🦀`, so it lies after the rendered hint.
    let view = EditorView::new(1280, 720, 1.0);
    let pane = view.metrics(1).panes[0];
    let cell_w = view.mono_cell_width_logical();
    let caret = view
        .caret_rect_px_in_pane_scrolled_for_line(
            0.0,
            0.0,
            &pane,
            0,
            6,
            6.0 * cell_w,
            2.0,
            None,
            &hints,
            Some(line_text),
        )
        .unwrap();
    let caret_visual_col = ((caret[0] - pane.text_origin_x_px) / cell_w).round() as usize;
    assert!(
        caret_visual_col > rendered_end,
        "caret for doc_col=6 (after non-BMP char + hint) was placed at visual col {caret_visual_col} inside rendered hint ending at {rendered_end}"
    );
    assert_eq!(caret_visual_col, 13);

    // Verify full pixel roundtrip across all columns of the non-BMP + inlay hint line at 1.0x and 2.0x.
    let line_len = doc.line_len_chars(0);
    for scale in [1.0f64, 2.0] {
        let scaled_view = EditorView::new(1280, 720, scale);
        let scaled_pane = scaled_view.metrics(1).panes[0];
        let scaled_cell_w = scaled_view.mono_cell_width_logical();
        let line_h_px = scaled_view.line_height_logical() * scale as f32;
        for (scroll_x, min_col) in [(0.0f32, 0usize), (16.0f32, 3usize)] {
            for col in min_col..=line_len {
                let caret_px = scaled_view
                    .caret_rect_px_in_pane_scrolled_for_line(
                        0.0,
                        scroll_x,
                        &scaled_pane,
                        0,
                        col,
                        col as f32 * scaled_cell_w,
                        2.0,
                        None,
                        &hints,
                        Some(line_text),
                    )
                    .expect("caret visible");
                let (hit_line, hit_col) = scaled_view.pixel_to_line_col_in_pane_ex(
                    &scaled_pane,
                    0.0,
                    scroll_x,
                    &doc,
                    caret_px[0] as f64,
                    (caret_px[1] + line_h_px * 0.5) as f64,
                    None,
                    &hints,
                );
                assert_eq!(
                    (hit_line, hit_col),
                    (0, col),
                    "non-BMP inlay roundtrip failed at scale={scale}, scroll_x={scroll_x}, col={col}"
                );
            }
        }
    }
}

#[test]
fn ui_peek_widget_flipped_near_bottom_and_zoomed_anchor() {
    let mut peek = PeekWidgetState::new();
    let targets = vec![
        PeekTargetItem {
            target: LocationTarget {
                path: PathBuf::from("/tmp/a.rs"),
                line: 2,
                col: 4,
            },
            preview_lines: vec!["fn a() {}".to_string(); 6],
            preview_start_line: 0,
            label: "fn a() {}".to_string(),
        },
        PeekTargetItem {
            target: LocationTarget {
                path: PathBuf::from("/tmp/b.rs"),
                line: 10,
                col: 2,
            },
            preview_lines: vec!["fn b() {}".to_string(); 6],
            preview_start_line: 8,
            label: "fn b() {}".to_string(),
        },
    ];
    peek.open(PeekMode::References, 18, 4, targets);

    for scale in [1.0f64, 2.0] {
        let mut view = EditorView::new(1280 * scale as u32, 720 * scale as u32, scale);
        view.set_font_metrics(20.0, 28.0, 40);
        let raw_pane = view.metrics(40).panes[0];
        let insets = pane_with_top_insets(raw_pane, 22.0 * scale as f32, 20.0 * scale as f32);
        let pane = insets.content_pane;
        let cell_w = view.mono_cell_width_logical();
        let caret = view
            .caret_rect_px_in_pane_scrolled_for_line(
                0.0,
                0.0,
                &pane,
                18,
                4,
                4.0 * cell_w,
                cell_w,
                None,
                &[],
                Some("    target_call();\n"),
            )
            .expect("caret near bottom visible");
        let layout = peek.layout(caret, pane.editor, scale as f32);
        // Must flip above the anchor line and stay strictly inside pane.editor.
        assert!(
            layout.card_rect_px[1] + layout.card_rect_px[3] <= caret[1] + 1.0,
            "peek card should flip above bottom anchor at scale={scale}: card={:?}, caret={:?}",
            layout.card_rect_px,
            caret
        );
        assert!(layout.card_rect_px[1] >= pane.editor[1]);
        assert!(layout.card_rect_px[1] + layout.card_rect_px[3] <= pane.editor[1] + pane.editor[3]);
        assert!(layout.visible_target_rows >= 2);
        let row1_y = layout.list_first_row_y_px + layout.row_height_px * 1.5;
        let row1_x = layout.list_rect_px[0] + 8.0;
        assert_eq!(peek.hit_test_target_row(&layout, row1_x, row1_y), Some(1));
    }
}

#[test]
fn s5_file_watcher_async_discard_race_with_live_thread() {
    let dir = TempDirGuard::new("watcher_live_race");
    let tracked = dir.path.join("tracked.txt");
    let untracked = dir.path.join("untracked.txt");
    fs::write(&tracked, "modified\n").unwrap();
    fs::write(&untracked, "temp\n").unwrap();

    let (mut watcher, rx) = FileWatcher::start(Duration::from_millis(15));
    watcher.watch_file(&tracked);
    watcher.watch_file(&untracked);

    // Simulate async git discard of tracked file: begin_self_write before background thread writes.
    watcher.begin_self_write(&tracked);
    let tracked_bg = tracked.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        fs::write(&tracked_bg, "v1\n").unwrap();
    });
    // Trigger wake while pending is active.
    std::thread::sleep(Duration::from_millis(35));
    watcher.wake_now();
    handle.join().unwrap();
    watcher.record_self_write(&tracked);
    watcher.wake_now();

    // Simulate async git discard of untracked file: begin_self_write -> delete -> record_self_delete.
    watcher.begin_self_write(&untracked);
    let untracked_bg = untracked.clone();
    let handle_del = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        fs::remove_file(&untracked_bg).unwrap();
    });
    std::thread::sleep(Duration::from_millis(30));
    watcher.wake_now();
    handle_del.join().unwrap();
    watcher.record_self_delete(&untracked);
    watcher.wake_now();

    std::thread::sleep(Duration::from_millis(40));
    watcher.stop();

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(
        events.is_empty(),
        "live watcher emitted spurious events during async discard race: {events:?}"
    );
}

#[test]
fn exclusion_grep_zero_minimap_and_zero_section6_across_crates() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates_dir = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("crates");
    let forbidden = [
        "minimap",
        "debugger",
        "dap_",
        "task_runner",
        "test_explorer",
        "vim_mode",
        "remote_dev",
        "plugin_system",
        "extension_host",
        "ai_completion",
        "ai_chat",
        "markdown_preview",
        "html_preview",
        "image_preview",
    ];

    let mut stack = vec![crates_dir];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                if p.file_name().and_then(|n| n.to_str()) == Some("tests") {
                    continue;
                }
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                let text = fs::read_to_string(&p).unwrap();
                for (line_no, line) in text.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    let lower = trimmed.to_ascii_lowercase();
                    for term in forbidden {
                        assert!(
                            !lower.contains(term),
                            "forbidden exclusion term `{term}` found in {}:{}: {trimmed}",
                            p.display(),
                            line_no + 1
                        );
                    }
                }
            }
        }
    }
}
