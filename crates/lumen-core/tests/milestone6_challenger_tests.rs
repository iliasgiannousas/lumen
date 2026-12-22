use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{
    FileTree, LumenConfig, load_config_from_path, parse_hex_color, save_config_to_path,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_m6_ch_{prefix}_{pid}_{id}"));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn config_toml_nan_inf_negative_zero_and_invalid_int_handling() {
    let dir = TempDirGuard::new("cfg_floats");
    let path = dir.path.join("config.toml");

    let toml_nan_inf = r#"
[editor]
font_size = nan
line_height = inf
tab_size = 0

[ui]
sidebar_width = -inf
"#;
    fs::write(&path, toml_nan_inf).unwrap();
    let (cfg, warn) = load_config_from_path(&path);
    assert!(
        warn.is_none(),
        "TOML nan/inf should parse and sanitize: {warn:?}"
    );
    assert_eq!(cfg.editor.font_size, 18.0);
    assert_eq!(cfg.editor.line_height, 26.0);
    assert_eq!(cfg.editor.tab_size, 1);
    assert_eq!(cfg.ui.sidebar_width, 240.0);

    let toml_neg_zero = r#"
[editor]
font_size = -0.0
line_height = -12.5
tab_size = 999

[ui]
sidebar_width = -50.0
"#;
    fs::write(&path, toml_neg_zero).unwrap();
    let (cfg2, warn2) = load_config_from_path(&path);
    assert!(warn2.is_none());
    assert_eq!(cfg2.editor.font_size, 18.0);
    assert_eq!(cfg2.editor.line_height, 26.0);
    assert_eq!(cfg2.editor.tab_size, 16);
    assert_eq!(cfg2.ui.sidebar_width, 160.0);

    // Zero sidebar_width clamps to 160.0; negative usize tab_size fails parse without touching file.
    let toml_bad_tab = "[editor]\ntab_size = -1\n";
    fs::write(&path, toml_bad_tab).unwrap();
    let (cfg3, warn3) = load_config_from_path(&path);
    assert!(warn3.is_some());
    assert_eq!(cfg3, LumenConfig::default());
    assert_eq!(fs::read_to_string(&path).unwrap(), toml_bad_tab);

    // Saving config with NaN/Inf sanitizes before writing so reload is clean.
    let mut dirty_cfg = LumenConfig::default();
    dirty_cfg.editor.font_size = f32::NAN;
    dirty_cfg.editor.line_height = f32::INFINITY;
    dirty_cfg.ui.sidebar_width = f32::NEG_INFINITY;
    save_config_to_path(&dirty_cfg, &path).unwrap();
    let (reloaded, warn4) = load_config_from_path(&path);
    assert!(warn4.is_none());
    assert_eq!(reloaded.editor.font_size, 18.0);
    assert_eq!(reloaded.editor.line_height, 26.0);
    assert_eq!(reloaded.ui.sidebar_width, 240.0);
}

#[test]
fn config_hex_color_edge_cases() {
    for bad in [
        "#123",
        "#12345678",
        "123456",
        "#GGGGGG",
        " #112233",
        "#112233 ",
        "#11 223",
        "\t#112233",
        "#11223\n",
    ] {
        assert_eq!(parse_hex_color(bad), None, "expected None for {bad:?}");
    }
    assert_eq!(parse_hex_color("#000000"), Some((0, 0, 0)));
    assert_eq!(parse_hex_color("#ffffff"), Some((255, 255, 255)));
}

#[cfg(unix)]
#[test]
fn config_atomic_save_readonly_parent_preserves_existing_file_and_leaves_no_tmp() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDirGuard::new("cfg_ro");
    let sub = dir.path.join("ro_dir");
    fs::create_dir_all(&sub).unwrap();
    let cfg_path = sub.join("config.toml");
    let original = "[editor]\nfont_size = 19.0\n";
    fs::write(&cfg_path, original).unwrap();

    fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap();
    let res = save_config_to_path(&LumenConfig::default(), &cfg_path);
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(res.is_err(), "saving into read-only dir should fail");
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), original);
    let entries: Vec<String> = fs::read_dir(&sub)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["config.toml".to_string()]);
}

#[test]
fn file_tree_lazy_across_1000_locked_subdirs_and_deep_nesting() {
    let dir = TempDirGuard::new("ft_scale");
    let root = &dir.path;

    // 1000 sibling dirs + deep 200-level chain to verify FileTree::new never walks unexpanded dirs.
    for i in 0..1000 {
        let d = root.join(format!("dir_{i:04}"));
        fs::create_dir(&d).unwrap();
        if i < 5 {
            fs::write(d.join("never_loaded.txt"), "").unwrap();
        }
    }

    let mut deep = root.join("deep_chain");
    for level in 0..200 {
        deep = deep.join(format!("l{level}"));
    }
    fs::create_dir_all(&deep).unwrap();
    let deep_leaf = deep.join("target.rs");
    fs::write(&deep_leaf, "").unwrap();

    let mut tree = FileTree::new(root);
    assert_eq!(tree.rows().len(), 1001);
    assert!(!tree.rows().iter().any(|r| r.name == "never_loaded.txt"));
    assert!(!tree.rows().iter().any(|r| r.name == "target.rs"));

    // Reveal 200-level deep file cleanly.
    assert!(tree.reveal_path(&deep_leaf));
    assert_eq!(tree.selected_row().unwrap().name, "target.rs");
    assert_eq!(tree.selected_row().unwrap().depth, 201);
}

#[test]
fn file_tree_gitignore_whitelist_negation_collapse_and_deleted_expanded_dir() {
    let dir = TempDirGuard::new("ft_gi_neg");
    let root = &dir.path;

    fs::write(root.join(".gitignore"), "*.log\n!important.log\n").unwrap();
    fs::write(root.join("debug.log"), "").unwrap();
    fs::write(root.join("important.log"), "").unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("sub/other.log"), "").unwrap();
    fs::write(root.join("sub/important.log"), "").unwrap();
    fs::create_dir_all(root.join("ephemeral/inner")).unwrap();
    fs::write(root.join("ephemeral/inner/x.rs"), "").unwrap();

    let mut tree = FileTree::new(root);
    let root_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert!(root_names.contains(&"important.log"));
    assert!(!root_names.contains(&"debug.log"));

    // Expand ephemeral and sub, select inside ephemeral, then delete ephemeral from disk and refresh.
    let eph_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "ephemeral")
        .unwrap();
    assert!(tree.expand(eph_idx));
    let inner_idx = tree.rows().iter().position(|r| r.name == "inner").unwrap();
    assert!(tree.expand(inner_idx));
    let x_idx = tree.rows().iter().position(|r| r.name == "x.rs").unwrap();
    tree.select(x_idx);
    tree.set_scroll_offset(x_idx);

    fs::remove_dir_all(root.join("ephemeral")).unwrap();
    tree.refresh();

    assert!(!tree.rows().iter().any(|r| r.name == "ephemeral"));
    assert!(tree.selected_index() < tree.rows().len());
    assert!(tree.scroll_offset() < tree.rows().len());

    // Expand sub and verify whitelist negation propagates into subdir.
    let sub_idx = tree.rows().iter().position(|r| r.name == "sub").unwrap();
    assert!(tree.expand(sub_idx));
    let sub_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert!(sub_names.iter().filter(|&&n| n == "important.log").count() == 2);
    assert!(!sub_names.contains(&"other.log"));

    // collapse_or_parent on root-level collapsed dir returns false; on root-level file returns false.
    assert!(tree.collapse_or_parent(sub_idx)); // collapses `sub`
    assert!(!tree.rows()[sub_idx].is_expanded);
    assert!(!tree.collapse_or_parent(sub_idx)); // already collapsed at depth 0

    let file_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "important.log")
        .unwrap();
    assert!(!tree.collapse_or_parent(file_idx));

    // Outside-root reveal fails cleanly.
    assert!(!tree.reveal_path(Path::new("/nonexistent/outside/path.rs")));
}
