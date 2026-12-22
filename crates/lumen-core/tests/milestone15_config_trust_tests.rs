use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{
    Document, TrustStore, canonicalize_workspace_path, default_workspace_config_toml,
    ensure_default_workspace_config_file, load_merged_config_from_paths, merge_toml_tables,
    resolve_trusted_workspaces_path_with_env, strip_restricted_workspace_keys,
    workspace_config_path,
};

fn temp_dir(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lumen_m15_{prefix}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn raw_toml_deep_merge_preserves_global_sections() {
    let dir = temp_dir("merge");
    let global_path = dir.join("config.toml");
    let ws_root = dir.join("project");
    let ws_cfg = workspace_config_path(&ws_root);
    fs::create_dir_all(ws_cfg.parent().unwrap()).unwrap();

    fs::write(
        &global_path,
        r##"
[editor]
font_size = 20.0
tab_size = 4

[ui]
sidebar_visible = true
sidebar_width = 300.0

[theme]
preset = "nord-minimal"

[lsp]
auto_start = true
rust_analyzer_path = "/usr/local/bin/ra"
"##,
    )
    .unwrap();

    fs::write(
        &ws_cfg,
        r##"
[editor]
tab_size = 2
"##,
    )
    .unwrap();

    let result = load_merged_config_from_paths(Some(&global_path), Some(&ws_root), false);
    assert!(result.global_warning.is_none());
    assert!(result.workspace_warning.is_none());
    assert!(result.has_workspace_config);
    assert!(result.restricted_keys.is_empty());

    assert_eq!(result.config.editor.tab_size, 2);
    assert_eq!(result.config.editor.font_size, 20.0);
    assert!(result.config.ui.sidebar_visible);
    assert_eq!(result.config.ui.sidebar_width, 300.0);
    assert_eq!(result.config.theme.preset, "nord-minimal");
    assert!(result.config.lsp.auto_start);
    assert_eq!(
        result.config.lsp.rust_analyzer_path,
        "/usr/local/bin/ra"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn untrusted_workspace_strips_restricted_keys_but_keeps_safe_overrides() {
    let dir = temp_dir("trust_boundary");
    let global_path = dir.join("config.toml");
    let ws_root = dir.join("untrusted_repo");
    let ws_cfg = workspace_config_path(&ws_root);
    fs::create_dir_all(ws_cfg.parent().unwrap()).unwrap();

    fs::write(
        &global_path,
        r##"
[terminal]
shell = "/bin/zsh"
auto_start = false

[lsp]
auto_start = false
rust_analyzer_path = "rust-analyzer"
"##,
    )
    .unwrap();

    fs::write(
        &ws_cfg,
        r##"
[editor]
tab_size = 2

[theme]
preset = "gruvbox-dark"

[search]
case_sensitive = true

[git]
diff_markers = false

[session]
save_on_exit = false

[terminal]
shell = "/bin/evil"
auto_start = true
font_size = 16.0

[lsp]
auto_start = true
rust_analyzer_path = "/tmp/fake-ra"

[lsp.servers.php]
command = "/tmp/evil-php"
args = ["--stdio"]
auto_start = true
initialization_options = { evil = true }
"##,
    )
    .unwrap();

    // Untrusted: safe keys apply, restricted keys stripped.
    let untrusted = load_merged_config_from_paths(Some(&global_path), Some(&ws_root), false);
    assert_eq!(untrusted.config.editor.tab_size, 2);
    assert_eq!(untrusted.config.theme.preset, "gruvbox-dark");
    assert!(untrusted.config.search.case_sensitive);
    assert!(!untrusted.config.git.diff_markers);
    assert!(!untrusted.config.session.save_on_exit);
    assert_eq!(untrusted.config.terminal.font_size, 16.0);
    assert_eq!(untrusted.config.terminal.shell, "/bin/zsh");
    assert!(!untrusted.config.terminal.auto_start);
    assert!(!untrusted.config.lsp.auto_start);
    assert_eq!(untrusted.config.lsp.rust_analyzer_path, "rust-analyzer");
    assert_eq!(
        untrusted.restricted_keys,
        vec![
            "lsp.auto_start",
            "lsp.rust_analyzer_path",
            "lsp.servers.php.args",
            "lsp.servers.php.auto_start",
            "lsp.servers.php.command",
            "lsp.servers.php.initialization_options",
            "terminal.auto_start",
            "terminal.shell",
        ]
    );

    // Trusted: all keys apply.
    let trusted = load_merged_config_from_paths(Some(&global_path), Some(&ws_root), true);
    assert!(trusted.restricted_keys.is_empty());
    assert_eq!(trusted.config.terminal.shell, "/bin/evil");
    assert!(trusted.config.terminal.auto_start);
    assert!(trusted.config.lsp.auto_start);
    assert_eq!(trusted.config.lsp.rust_analyzer_path, "/tmp/fake-ra");
    assert_eq!(
        trusted.config.lsp.servers["php"].command.as_deref(),
        Some("/tmp/evil-php")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn broken_workspace_toml_falls_back_to_global_without_overwriting() {
    let dir = temp_dir("broken_ws");
    let global_path = dir.join("config.toml");
    let ws_root = dir.join("repo");
    let ws_cfg = workspace_config_path(&ws_root);
    fs::create_dir_all(ws_cfg.parent().unwrap()).unwrap();

    let global_src = "[editor]\ntab_size = 6\n";
    let broken_ws = "[editor\nnot valid toml =";
    fs::write(&global_path, global_src).unwrap();
    fs::write(&ws_cfg, broken_ws).unwrap();

    let result = load_merged_config_from_paths(Some(&global_path), Some(&ws_root), true);
    assert!(result.global_warning.is_none());
    assert!(result.workspace_warning.is_some());
    assert!(result.has_workspace_config);
    assert_eq!(result.config.editor.tab_size, 6);

    // Neither file was overwritten.
    assert_eq!(fs::read_to_string(&global_path).unwrap(), global_src);
    assert_eq!(fs::read_to_string(&ws_cfg).unwrap(), broken_ws);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn merge_toml_tables_replaces_arrays_and_scalars() {
    let mut base: toml::Value = toml::from_str(
        r#"
[lsp.servers.rust]
args = ["a", "b"]
enabled = true
"#,
    )
    .unwrap();
    let overlay: toml::Value = toml::from_str(
        r#"
[lsp.servers.rust]
args = ["c"]
"#,
    )
    .unwrap();
    merge_toml_tables(&mut base, overlay);
    let rust = &base["lsp"]["servers"]["rust"];
    assert_eq!(rust["args"].as_array().unwrap().len(), 1);
    assert_eq!(rust["args"][0].as_str(), Some("c"));
    assert_eq!(rust["enabled"].as_bool(), Some(true));
}

#[test]
fn strip_restricted_handles_empty_or_non_table() {
    let mut val = toml::Value::String("not-a-table".to_string());
    assert!(strip_restricted_workspace_keys(&mut val).is_empty());
}

#[test]
fn default_workspace_config_parses_cleanly() {
    let val: toml::Value = toml::from_str(default_workspace_config_toml()).unwrap();
    assert!(val.is_table());

    let dir = temp_dir("default_ws_cfg");
    let (path, created) = ensure_default_workspace_config_file(&dir).unwrap();
    assert!(created);
    assert!(path.exists());
    let (_, created_again) = ensure_default_workspace_config_file(&dir).unwrap();
    assert!(!created_again);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn trust_store_roundtrip_and_canonicalization() {
    let dir = temp_dir("trust_store");
    let store_path = dir.join("trusted_workspaces.json");
    let ws = dir.join("my_repo");
    fs::create_dir_all(&ws).unwrap();

    let mut store = TrustStore::new();
    assert!(!store.is_trusted(&ws));
    assert!(store.trust(&ws));
    assert!(!store.trust(&ws));
    assert!(store.is_trusted(&ws));
    assert_eq!(store.list(), vec![canonicalize_workspace_path(&ws)]);

    store.save_to_path(&store_path).unwrap();
    let (reloaded, warn) = TrustStore::load_from_path(&store_path);
    assert!(warn.is_none());
    assert!(reloaded.is_trusted(&ws));

    let mut reloaded = reloaded;
    assert!(reloaded.untrust(&ws));
    assert!(!reloaded.is_trusted(&ws));

    // Corrupt JSON handled cleanly.
    fs::write(&store_path, "{ invalid json").unwrap();
    let (fallback, warn) = TrustStore::load_from_path(&store_path);
    assert!(warn.is_some());
    assert!(fallback.list().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn trust_store_path_resolves_next_to_config_toml() {
    let linux = resolve_trusted_workspaces_path_with_env(
        false,
        Some(OsStr::new("/tmp/xdg")),
        Some(OsStr::new("/home/u")),
        None,
    );
    assert_eq!(
        linux,
        Some(PathBuf::from("/tmp/xdg/lumen/trusted_workspaces.json"))
    );

    let win = resolve_trusted_workspaces_path_with_env(
        true,
        None,
        None,
        Some(OsStr::new("C:\\Users\\u\\AppData\\Roaming")),
    );
    assert_eq!(
        win,
        Some(
            PathBuf::from("C:\\Users\\u\\AppData\\Roaming")
                .join("lumen")
                .join("trusted_workspaces.json")
        )
    );
}

#[test]
fn document_save_atomic_preserves_existing_file_on_error() {
    let dir = temp_dir("atomic_doc");
    let file_path = dir.join("note.txt");
    fs::write(&file_path, "original content").unwrap();

    let mut doc = Document::open_file(&file_path).unwrap();
    doc.insert_str("UPDATED ");
    assert!(doc.is_dirty());

    // Saving to a path inside a non-existent directory fails cleanly.
    let bad_path = dir.join("no_such_dir").join("note.txt");
    assert!(doc.save_file_as(&bad_path).is_err());
    assert!(doc.is_dirty());
    assert_eq!(
        fs::read_to_string(&file_path).unwrap(),
        "original content"
    );

    // Normal atomic save succeeds and clears dirty flag.
    doc.save_file().unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(
        fs::read_to_string(&file_path).unwrap(),
        "UPDATED original content"
    );

    let _ = fs::remove_dir_all(&dir);
}
