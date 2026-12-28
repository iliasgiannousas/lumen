use std::ffi::OsStr;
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
use lumen_core::recent_workspaces::{
    RECENT_WORKSPACES_FILENAME, RecentWorkspacesStore, resolve_recent_workspaces_path_with_env,
};
use lumen_core::{BufferManager, Document, Language};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_s5_{prefix}_{pid}_{id}"));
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
fn file_ops_crud_and_edge_cases() {
    let dir = TempDirGuard::new("crud");
    let root = &dir.path;

    // Create file with nested parent creation
    let nested_file = root.join("src/mod/main.rs");
    assert_eq!(create_file(&nested_file).unwrap(), nested_file);
    assert!(nested_file.is_file());
    fs::write(&nested_file, "fn main() {}\n").unwrap();

    // Creating an existing file fails with AlreadyExists
    let err = create_file(&nested_file).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

    // Create dir & AlreadyExists
    let extra_dir = root.join("assets/icons");
    assert_eq!(create_dir(&extra_dir).unwrap(), extra_dir);
    assert!(extra_dir.is_dir());
    let dir_err = create_dir(&extra_dir).unwrap_err();
    assert_eq!(dir_err.kind(), std::io::ErrorKind::AlreadyExists);

    // Duplicate file creates `main copy.rs` then `main copy 2.rs`
    let dup1 = duplicate_path(&nested_file).unwrap();
    assert_eq!(dup1.file_name().unwrap(), "main copy.rs");
    assert_eq!(fs::read_to_string(&dup1).unwrap(), "fn main() {}\n");

    let dup2 = duplicate_path(&nested_file).unwrap();
    assert_eq!(dup2.file_name().unwrap(), "main copy 2.rs");

    // Duplicate dotfile without extension
    let env_file = root.join(".env");
    create_file(&env_file).unwrap();
    let dup_env = duplicate_path(&env_file).unwrap();
    assert_eq!(dup_env.file_name().unwrap(), ".env copy");

    // Duplicate directory recursively
    let dup_dir = duplicate_path(&root.join("src")).unwrap();
    assert_eq!(dup_dir.file_name().unwrap(), "src copy");
    assert!(dup_dir.join("mod/main.rs").is_file());

    // Rename refuses overwriting an existing different file
    let rename_err = rename_path(&dup1, &nested_file).unwrap_err();
    assert_eq!(rename_err.kind(), std::io::ErrorKind::AlreadyExists);

    let renamed = root.join("src/mod/entry.rs");
    rename_path(&dup1, &renamed).unwrap();
    assert!(!dup1.exists());
    assert!(renamed.is_file());

    // Move file into assets/icons
    let moved = move_path(&renamed, &extra_dir).unwrap();
    assert_eq!(moved, extra_dir.join("entry.rs"));
    assert!(moved.is_file());
    assert!(!renamed.exists());

    // Moving a directory into itself is rejected
    let self_move_err = move_path(&root.join("src"), &root.join("src/mod")).unwrap_err();
    assert_eq!(self_move_err.kind(), std::io::ErrorKind::InvalidInput);

    // Delete file and directory recursively
    delete_path(&moved).unwrap();
    assert!(!moved.exists());
    delete_path(&dup_dir).unwrap();
    assert!(!dup_dir.exists());
}

#[test]
fn file_ops_remap_open_buffers_updates_paths_and_languages() {
    let dir = TempDirGuard::new("remap");
    let root = &dir.path;
    fs::create_dir_all(root.join("pkg/sub")).unwrap();
    fs::create_dir_all(root.join("pkg2")).unwrap();

    let file_txt = root.join("notes.txt");
    let nested_file = root.join("pkg/sub/lib.txt");
    let sibling_file = root.join("pkg2/keep.txt");
    fs::write(&file_txt, "fn hello() {}\n").unwrap();
    fs::write(&nested_file, "fn nested() {}\n").unwrap();
    fs::write(&sibling_file, "stay\n").unwrap();

    let mut buffers = BufferManager::from_document(Document::open_file(&file_txt).unwrap());
    let id1 = buffers.buffer_ids()[0];
    let id2 = buffers.open_or_focus(&nested_file).unwrap();
    let id3 = buffers.open_or_focus(&sibling_file).unwrap();

    assert_eq!(buffers.get(id1).unwrap().language(), Language::PlainText);

    // Rename single file from .txt -> .rs
    let file_rs = root.join("notes.rs");
    rename_path(&file_txt, &file_rs).unwrap();
    let remapped_single = remap_open_buffers(&mut buffers, &file_txt, &file_rs);
    assert_eq!(remapped_single.len(), 1);
    assert_eq!(buffers.get(id1).unwrap().path(), Some(file_rs.as_path()));
    assert_eq!(buffers.get(id1).unwrap().language(), Language::Rust);

    // Rename directory `pkg` -> `crates` (must not affect `pkg2`)
    let old_dir = root.join("pkg");
    let new_dir = root.join("crates");
    rename_path(&old_dir, &new_dir).unwrap();
    let remapped_dir = remap_open_buffers(&mut buffers, &old_dir, &new_dir);
    assert_eq!(remapped_dir.len(), 1);
    assert_eq!(
        buffers.get(id2).unwrap().path(),
        Some(new_dir.join("sub/lib.txt").as_path())
    );
    assert_eq!(
        buffers.get(id3).unwrap().path(),
        Some(sibling_file.as_path())
    );

    // Find open buffers under `crates`
    let under_crates = find_buffers_under_path(&buffers, &new_dir);
    assert_eq!(under_crates, vec![id2]);
}

#[test]
fn file_ops_windows_verbatim_prefix_stripping_and_reveal_errors() {
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\C:\Users\dev\lumen\main.rs"),
        r"C:\Users\dev\lumen\main.rs"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\UNC\fileserver\share\repo\src\lib.rs"),
        r"\\fileserver\share\repo\src\lib.rs"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"\\?\unc\host\share\a.txt"),
        r"\\host\share\a.txt"
    );
    assert_eq!(
        strip_windows_verbatim_prefix(r"D:\plain\path.rs"),
        r"D:\plain\path.rs"
    );
    assert_eq!(
        format_explorer_select_arg(Path::new(r"\\?\C:\repo\Cargo.toml")),
        r"/select,C:\repo\Cargo.toml"
    );
    assert_eq!(
        format_explorer_select_arg(Path::new(r"\\?\UNC\srv\share\a.rs")),
        r"/select,\\srv\share\a.rs"
    );

    let missing_err = reveal_in_os_file_manager(Path::new("/definitely/missing/lumen_file.rs"))
        .expect_err("missing path should error");
    assert_eq!(missing_err.kind(), std::io::ErrorKind::NotFound);

    let empty_err = reveal_in_os_file_manager(Path::new("")).expect_err("empty path should error");
    assert_eq!(empty_err.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn file_watcher_self_write_suppression_external_changes_and_deletion() {
    let dir = TempDirGuard::new("watcher");
    let root = &dir.path;
    let watched_file = root.join("doc.txt");
    fs::write(&watched_file, "initial").unwrap();

    let watcher = FileWatcher::new_manual();
    watcher.watch_file(&watched_file);
    watcher.watch_workspace_root(root);

    // Baseline poll emits nothing
    assert!(watcher.poll_once().is_empty());

    // Self-write with record_self_write suppresses ModifiedOnDisk
    fs::write(&watched_file, "saved by lumen self-write").unwrap();
    watcher.record_self_write(&watched_file);
    let after_self_write = watcher.poll_once();
    assert!(
        !after_self_write
            .iter()
            .any(|e| matches!(e, FileWatchEvent::ModifiedOnDisk(_))),
        "self-write should not trigger ModifiedOnDisk: {after_self_write:?}"
    );

    // External modification triggers ModifiedOnDisk
    fs::write(&watched_file, "modified externally with different length!").unwrap();
    let after_external = watcher.poll_once();
    assert!(
        after_external.contains(&FileWatchEvent::ModifiedOnDisk(watched_file.clone())),
        "expected ModifiedOnDisk, got {after_external:?}"
    );

    // Creating a new workspace file triggers WorkspaceTreeChanged
    let new_file = root.join("added.rs");
    fs::write(&new_file, "pub fn x() {}").unwrap();
    let after_add = watcher.poll_once();
    assert!(
        after_add.contains(&FileWatchEvent::WorkspaceTreeChanged(root.to_path_buf())),
        "expected WorkspaceTreeChanged, got {after_add:?}"
    );

    // Deleting watched file triggers DeletedOnDisk + WorkspaceTreeChanged
    fs::remove_file(&watched_file).unwrap();
    let after_delete = watcher.poll_once();
    assert!(after_delete.contains(&FileWatchEvent::DeletedOnDisk(watched_file.clone())));
    assert!(after_delete.contains(&FileWatchEvent::WorkspaceTreeChanged(root.to_path_buf())));

    // Explicit stat-based self-write suppression check
    let synthetic_time = SystemTime::UNIX_EPOCH + Duration::from_secs(12345);
    watcher.record_self_write_stat(&watched_file, synthetic_time, 10);
    assert!(watcher.self_write_count() >= 1);
}

#[test]
fn file_watcher_background_thread_emits_and_stops_cleanly() {
    let dir = TempDirGuard::new("watcher_bg");
    let file = dir.path.join("live.txt");
    fs::write(&file, "v1").unwrap();

    let (mut watcher, rx) = FileWatcher::start(Duration::from_millis(25));
    watcher.watch_file(&file);

    // Self-write should be suppressed on background thread
    watcher.begin_self_write(&file);
    fs::write(&file, "v2_self_written").unwrap();
    watcher.record_self_write(&file);
    std::thread::sleep(Duration::from_millis(80));
    while let Ok(ev) = rx.try_recv() {
        assert!(
            !matches!(ev, FileWatchEvent::ModifiedOnDisk(_)),
            "unexpected ModifiedOnDisk for self-write: {ev:?}"
        );
    }

    // External write should be emitted on background thread
    fs::write(&file, "v3_external_edit_longer_payload").unwrap();
    let ev = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("expected background ModifiedOnDisk event");
    assert_eq!(ev, FileWatchEvent::ModifiedOnDisk(file.clone()));

    watcher.stop();
}

#[test]
fn file_tree_gitignore_modes_dotfiles_and_fuzzy_filter() {
    let dir = TempDirGuard::new("tree_modes");
    let root = &dir.path;
    fs::write(root.join(".gitignore"), "*.log\ndist/\n").unwrap();
    fs::write(root.join(".hidden"), "secret\n").unwrap();
    fs::write(root.join(".env"), "KEY=1\n").unwrap();
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::create_dir_all(root.join("dist")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("src/nested/helper.rs"), "pub fn h() {}\n").unwrap();
    fs::write(root.join("app.log"), "ignored\n").unwrap();
    fs::write(root.join("dist/bundle.js"), "ignored\n").unwrap();

    let mut tree = FileTree::new(root);
    // Default is Hide + show_dotfiles = true
    assert_eq!(tree.gitignore_mode(), GitIgnoreMode::Hide);
    assert!(tree.show_dotfiles());
    let hide_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert!(!hide_names.contains(&"app.log"));
    assert!(!hide_names.contains(&"dist"));
    assert!(hide_names.contains(&".env"));
    assert!(hide_names.contains(&".hidden"));

    // Dim shows ignored rows with TreeRowMeta.is_ignored == true
    tree.set_gitignore_mode(GitIgnoreMode::Dim);
    let log_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "app.log")
        .unwrap();
    let dist_idx = tree.rows().iter().position(|r| r.name == "dist").unwrap();
    let src_idx = tree.rows().iter().position(|r| r.name == "src").unwrap();
    assert!(tree.row_meta(log_idx).unwrap().is_ignored);
    assert!(tree.row_meta(dist_idx).unwrap().is_ignored);
    assert!(!tree.row_meta(src_idx).unwrap().is_ignored);
    assert_eq!(tree.rows().len(), tree.rows_meta().len());

    // Show keeps ignored rows visible as well
    assert_eq!(tree.cycle_gitignore_mode(), GitIgnoreMode::Show);
    assert!(tree.rows().iter().any(|r| r.name == "app.log"));

    // Hiding dotfiles removes .gitignore, .hidden, .env
    assert!(!tree.toggle_dotfiles());
    assert!(!tree.rows().iter().any(|r| r.name.starts_with('.')));
    assert!(tree.toggle_dotfiles());
    let dot_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == ".hidden")
        .unwrap();
    assert!(tree.row_meta(dot_idx).unwrap().is_dotfile);

    // Fuzzy filter finds nested helper.rs and auto-expands ancestor dirs without mutating pre-filter expanded state
    tree.set_gitignore_mode(GitIgnoreMode::Hide);
    tree.set_filter_query("helper");
    let filtered_names: Vec<(&str, usize, bool)> = tree
        .rows()
        .iter()
        .map(|r| (r.name.as_str(), r.depth, r.is_expanded))
        .collect();
    assert_eq!(
        filtered_names,
        vec![
            ("src", 0, true),
            ("nested", 1, true),
            ("helper.rs", 2, false),
        ]
    );
    assert_eq!(tree.rows().len(), tree.rows_meta().len());

    tree.clear_filter();
    // Pre-filter expansion state was preserved (src was collapsed)
    let src_after = tree.rows().iter().find(|r| r.name == "src").unwrap();
    assert!(!src_after.is_expanded);
}

#[test]
fn recent_workspaces_mru_dedup_pin_missing_and_persistence() {
    let dir = TempDirGuard::new("recent_ws");
    let ws1 = dir.path.join("alpha");
    let ws2 = dir.path.join("beta");
    let ws3 = dir.path.join("gamma");
    fs::create_dir_all(&ws1).unwrap();
    fs::create_dir_all(&ws2).unwrap();
    fs::create_dir_all(&ws3).unwrap();

    let store_path = dir.path.join(RECENT_WORKSPACES_FILENAME);
    let (empty, warn) = RecentWorkspacesStore::load_from_path(&store_path);
    assert!(empty.is_empty());
    assert!(warn.is_none());

    let mut store = RecentWorkspacesStore::new();
    store.record_open(&ws1);
    store.record_open(&ws2);
    store.record_open(&ws3);
    let names: Vec<&str> = store.entries().iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["gamma", "beta", "alpha"]);

    // Re-opening ws1 deduplicates and moves it to front
    store.record_open(&ws1);
    assert_eq!(store.len(), 3);
    let names: Vec<&str> = store.entries().iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["alpha", "gamma", "beta"]);

    // Pinning beta puts it first
    assert_eq!(store.toggle_pin(&ws2), Some(true));
    assert!(store.entries()[0].pinned);
    assert_eq!(store.entries()[0].name, "beta");

    // Re-opening gamma updates MRU among unpinned without unpinning beta
    store.record_open(&ws3);
    let names: Vec<(&str, bool)> = store
        .entries()
        .iter()
        .map(|e| (e.name.as_str(), e.pinned))
        .collect();
    assert_eq!(
        names,
        vec![("beta", true), ("gamma", false), ("alpha", false)]
    );

    // Save & reload
    store.save_to_path(&store_path).unwrap();
    let (mut reloaded, warn) = RecentWorkspacesStore::load_from_path(&store_path);
    assert!(warn.is_none());
    assert_eq!(reloaded, store);

    // Missing path detection & prune
    fs::remove_dir_all(&ws3).unwrap();
    assert_eq!(reloaded.missing_entries().len(), 1);
    assert_eq!(reloaded.prune_missing(), 1);
    assert_eq!(reloaded.len(), 2);

    assert!(reloaded.remove(&ws1));
    assert_eq!(reloaded.len(), 1);

    // Env path resolution
    let linux_path = resolve_recent_workspaces_path_with_env(
        false,
        Some(OsStr::new("/tmp/xdg")),
        Some(OsStr::new("/home/u")),
        None,
    )
    .unwrap();
    assert_eq!(
        linux_path,
        PathBuf::from("/tmp/xdg/lumen/recent_workspaces.json")
    );

    let win_path = resolve_recent_workspaces_path_with_env(
        true,
        None,
        None,
        Some(OsStr::new(r"C:\Users\u\AppData\Roaming")),
    )
    .unwrap();
    assert!(win_path.ends_with(RECENT_WORKSPACES_FILENAME));
}
