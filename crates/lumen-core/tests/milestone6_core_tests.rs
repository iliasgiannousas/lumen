use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{
    CommandId, CommandMatcher, EditorConfig, FileTree, GitConfig, LspConfig, LumenConfig,
    SearchConfig, TerminalConfig, ThemeConfig, UiConfig, all_command_ids, builtin_commands,
    default_config_toml, ensure_default_config_file, load_config_from_path, parse_hex_color,
    parse_hex_color_or, resolve_config_path_with_env, save_config_to_path,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_m6_{prefix}_{pid}_{id}"));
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
fn config_missing_file_returns_defaults_without_warning() {
    let dir = TempDirGuard::new("cfg_missing");
    let path = dir.path.join("nonexistent.toml");
    let (cfg, warning) = load_config_from_path(&path);
    assert_eq!(cfg, LumenConfig::default());
    assert!(warning.is_none());
}

#[test]
fn config_partial_toml_merges_with_defaults_and_sanitizes() {
    let dir = TempDirGuard::new("cfg_partial");
    let path = dir.path.join("config.toml");
    fs::write(
        &path,
        r##"
[editor]
font_size = 20.0
tab_size = 0

[ui]
sidebar_visible = true
sidebar_width = 999.0

[theme]
accent = "#112233"

[lsp]
rust_analyzer_path = "   "
"##,
    )
    .unwrap();

    let (cfg, warning) = load_config_from_path(&path);
    assert!(warning.is_none());
    assert_eq!(cfg.editor.font_size, 20.0);
    assert_eq!(cfg.editor.line_height, EditorConfig::default().line_height);
    assert_eq!(cfg.editor.tab_size, 1); // clamped 1..=16
    assert!(cfg.editor.insert_spaces);
    assert!(cfg.editor.show_line_numbers);

    assert!(cfg.ui.sidebar_visible);
    assert_eq!(cfg.ui.sidebar_width, 480.0); // clamped 160..=480
    assert!(cfg.ui.show_status_bar);

    assert_eq!(cfg.theme.accent.as_deref(), Some("#112233"));
    assert_eq!(cfg.theme.canvas_bg, ThemeConfig::default().canvas_bg);

    assert!(!cfg.lsp.auto_start);
    assert_eq!(
        cfg.lsp.rust_analyzer_path,
        LspConfig::default().rust_analyzer_path
    );

    let mut invalid_floats = LumenConfig::default();
    invalid_floats.editor.font_size = f32::NAN;
    invalid_floats.editor.line_height = -5.0;
    invalid_floats.ui.sidebar_width = f32::INFINITY;
    invalid_floats.editor.tab_size = 64;
    invalid_floats.sanitize();
    assert_eq!(invalid_floats.editor.font_size, 18.0);
    assert_eq!(invalid_floats.editor.line_height, 26.0);
    assert_eq!(invalid_floats.ui.sidebar_width, 240.0);
    assert_eq!(invalid_floats.editor.tab_size, 16);
}

#[test]
fn config_broken_toml_returns_warning_without_overwriting_file() {
    let dir = TempDirGuard::new("cfg_broken");
    let path = dir.path.join("config.toml");
    let broken = "[editor\nfont_size = \"oops\"\n";
    fs::write(&path, broken).unwrap();

    let (cfg, warning) = load_config_from_path(&path);
    assert_eq!(cfg, LumenConfig::default());
    assert!(warning.is_some());
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);
}

#[test]
fn config_read_error_returns_warning() {
    let dir = TempDirGuard::new("cfg_dir_err");
    let dir_as_file = dir.path.join("config.toml");
    fs::create_dir_all(&dir_as_file).unwrap();

    let (cfg, warning) = load_config_from_path(&dir_as_file);
    assert_eq!(cfg, LumenConfig::default());
    assert!(warning.is_some());
}

#[test]
fn config_hex_color_parsing_is_strict() {
    assert_eq!(parse_hex_color("#0E1015"), Some((0x0E, 0x10, 0x15)));
    assert_eq!(parse_hex_color("#f59e0b"), Some((0xF5, 0x9E, 0x0B)));
    assert_eq!(parse_hex_color("#aBcDeF"), Some((0xAB, 0xCD, 0xEF)));

    assert_eq!(parse_hex_color("0E1015"), None);
    assert_eq!(parse_hex_color("#FFF"), None);
    assert_eq!(parse_hex_color("#0E1015FF"), None);
    assert_eq!(parse_hex_color("#0E101G"), None);
    assert_eq!(parse_hex_color(" #0E1015"), None);
    assert_eq!(parse_hex_color("#0E1015 "), None);
    assert_eq!(parse_hex_color(""), None);
    assert_eq!(parse_hex_color("#0E101é"), None);

    assert_eq!(parse_hex_color_or("bad", (1, 2, 3)), (1, 2, 3));
    assert_eq!(parse_hex_color_or("#112233", (1, 2, 3)), (0x11, 0x22, 0x33));
}

#[test]
fn config_atomic_save_roundtrip_and_relative_path_guard() {
    let dir = TempDirGuard::new("cfg_save");
    let nested = dir.path.join("nested/sub/config.toml");

    let custom = LumenConfig {
        editor: EditorConfig {
            font_size: 22.0,
            line_height: 30.0,
            tab_size: 2,
            insert_spaces: false,
            show_line_numbers: false,
            ..EditorConfig::default()
        },
        ui: UiConfig {
            sidebar_visible: true,
            sidebar_width: 312.0,
            show_status_bar: false,
            ..UiConfig::default()
        },
        theme: ThemeConfig {
            accent: Some("#AABBCC".to_string()),
            ..ThemeConfig::default()
        },
        lsp: LspConfig {
            auto_start: true,
            rust_analyzer_path: "/usr/bin/rust-analyzer".to_string(),
            ..LspConfig::default()
        },
        search: SearchConfig::default(),
        terminal: TerminalConfig::default(),
        git: GitConfig::default(),
        session: Default::default(),
    };

    save_config_to_path(&custom, &nested).unwrap();
    let (loaded, warning) = load_config_from_path(&nested);
    assert!(warning.is_none());
    assert_eq!(loaded, custom);

    // Ensure no temp files were left behind in parent directory
    let entries: Vec<String> = fs::read_dir(nested.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["config.toml".to_string()]);

    // Empty / root paths are rejected cleanly
    assert!(save_config_to_path(&custom, Path::new("")).is_err());
    assert!(save_config_to_path(&custom, Path::new("/")).is_err());

    // Single-component relative path (where Path::parent() == Some("")) succeeds
    let prev_cwd = std::env::current_dir().unwrap();
    struct CwdReset(PathBuf);
    impl Drop for CwdReset {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }
    std::env::set_current_dir(&dir.path).unwrap();
    let _reset = CwdReset(prev_cwd);
    save_config_to_path(&custom, Path::new("rel_config.toml")).unwrap();
    let (rel_loaded, rel_warn) = load_config_from_path(Path::new("rel_config.toml"));
    assert!(rel_warn.is_none());
    assert_eq!(rel_loaded, custom);
}

#[test]
fn config_default_template_and_ensure_file() {
    let parsed: LumenConfig = toml::from_str(default_config_toml()).unwrap();
    assert_eq!(parsed, LumenConfig::default());

    let dir = TempDirGuard::new("cfg_ensure");
    let path = dir.path.join("lumen/config.toml");

    assert!(ensure_default_config_file(&path).unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), default_config_toml());

    let custom_text = "# keep me\n[editor]\nfont_size = 16.0\n";
    fs::write(&path, custom_text).unwrap();
    assert!(!ensure_default_config_file(&path).unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), custom_text);
}

#[test]
fn config_os_path_resolution() {
    assert_eq!(
        resolve_config_path_with_env(
            false,
            Some(OsStr::new("/xdg/cfg")),
            Some(OsStr::new("/home/alice")),
            Some(OsStr::new("C:\\Users\\Alice\\AppData\\Roaming")),
        ),
        Some(PathBuf::from("/xdg/cfg/lumen/config.toml"))
    );

    assert_eq!(
        resolve_config_path_with_env(
            false,
            Some(OsStr::new("")),
            Some(OsStr::new("/home/alice")),
            None,
        ),
        Some(PathBuf::from("/home/alice/.config/lumen/config.toml"))
    );

    assert_eq!(resolve_config_path_with_env(false, None, None, None), None);

    assert_eq!(
        resolve_config_path_with_env(
            true,
            Some(OsStr::new("/xdg/cfg")),
            Some(OsStr::new("/home/alice")),
            Some(OsStr::new("C:\\Users\\Alice\\AppData\\Roaming")),
        ),
        Some(
            PathBuf::from("C:\\Users\\Alice\\AppData\\Roaming")
                .join("lumen")
                .join("config.toml")
        )
    );

    assert_eq!(
        resolve_config_path_with_env(
            true,
            None,
            Some(OsStr::new("/home/alice")),
            Some(OsStr::new(""))
        ),
        None
    );
}

#[test]
fn file_tree_is_lazy_and_sorts_dirs_before_files_case_insensitively() {
    let dir = TempDirGuard::new("ft_lazy");
    let root = &dir.path;
    fs::create_dir_all(root.join("Beta_dir/deep")).unwrap();
    fs::create_dir_all(root.join("alpha_dir")).unwrap();
    fs::write(root.join("Beta_dir/deep/hidden_until_expanded.rs"), "").unwrap();
    fs::write(root.join("Beta_dir/inside.rs"), "").unwrap();
    fs::write(root.join("alpha_dir/first.rs"), "").unwrap();
    fs::write(root.join("Zebra.txt"), "").unwrap();
    fs::write(root.join("a_file.txt"), "").unwrap();
    fs::write(root.join("B_file.txt"), "").unwrap();

    let mut tree = FileTree::new(root);
    let names: Vec<(&str, usize, bool, bool)> = tree
        .rows()
        .iter()
        .map(|r| (r.name.as_str(), r.depth, r.is_dir, r.is_expanded))
        .collect();

    assert_eq!(
        names,
        vec![
            ("alpha_dir", 0, true, false),
            ("Beta_dir", 0, true, false),
            ("a_file.txt", 0, false, false),
            ("B_file.txt", 0, false, false),
            ("Zebra.txt", 0, false, false),
        ]
    );

    // Expanding Beta_dir loads ONLY Beta_dir's immediate children, not Beta_dir/deep's children
    assert!(tree.expand(1));
    assert!(!tree.expand(1)); // already expanded
    let expanded_names: Vec<(&str, usize, bool, bool)> = tree
        .rows()
        .iter()
        .map(|r| (r.name.as_str(), r.depth, r.is_dir, r.is_expanded))
        .collect();
    assert_eq!(
        expanded_names,
        vec![
            ("alpha_dir", 0, true, false),
            ("Beta_dir", 0, true, true),
            ("deep", 1, true, false),
            ("inside.rs", 1, false, false),
            ("a_file.txt", 0, false, false),
            ("B_file.txt", 0, false, false),
            ("Zebra.txt", 0, false, false),
        ]
    );
    assert!(
        !tree
            .rows()
            .iter()
            .any(|r| r.name == "hidden_until_expanded.rs")
    );
}

#[test]
fn file_tree_ignores_standard_dirs_and_nested_gitignore() {
    let dir = TempDirGuard::new("ft_ignore");
    let root = &dir.path;
    fs::write(root.join(".gitignore"), "*.log\nbuild/\n").unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("target/debug")).unwrap();
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(root.join("build")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();

    fs::write(root.join("src/.gitignore"), "!keep.log\n").unwrap();
    fs::write(root.join("src/main.rs"), "").unwrap();
    fs::write(root.join("src/keep.log"), "").unwrap();
    fs::write(root.join("src/drop.log"), "").unwrap();
    fs::write(root.join("app.log"), "").unwrap();
    fs::write(root.join("Cargo.toml"), "").unwrap();

    let mut tree = FileTree::new(root);
    let top_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(top_names, vec!["src", ".gitignore", "Cargo.toml"]);

    assert!(tree.toggle_expand(0));
    let all_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        all_names,
        vec![
            "src",
            ".gitignore",
            "keep.log",
            "main.rs",
            ".gitignore",
            "Cargo.toml",
        ]
    );
}

#[test]
fn file_tree_shows_gitignored_env_files() {
    let dir = TempDirGuard::new("ft_env");
    let root = &dir.path;
    fs::write(root.join(".gitignore"), ".env\n.env.*\n*.log\n").unwrap();
    fs::write(root.join(".env"), "SECRET=1\n").unwrap();
    fs::write(root.join(".env.local"), "LOCAL=1\n").unwrap();
    fs::write(root.join(".env.example"), "SECRET=\n").unwrap();
    fs::write(root.join("app.log"), "ignored\n").unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("sub/.env"), "SUB=1\n").unwrap();
    fs::write(root.join("sub/.env.production"), "PROD=1\n").unwrap();
    fs::write(root.join("sub/debug.log"), "ignored\n").unwrap();

    let mut tree = FileTree::new(root);
    let top_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        top_names,
        vec!["sub", ".env", ".env.example", ".env.local", ".gitignore"]
    );

    assert!(tree.toggle_expand(0));
    let all_names: Vec<&str> = tree.rows().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        all_names,
        vec![
            "sub",
            ".env",
            ".env.production",
            ".env",
            ".env.example",
            ".env.local",
            ".gitignore",
        ]
    );
}

#[test]
fn file_tree_navigation_collapse_refresh_scroll_and_reveal() {
    let dir = TempDirGuard::new("ft_nav");
    let root = &dir.path;
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::write(root.join("a/b/leaf.rs"), "").unwrap();
    fs::write(root.join("root.txt"), "").unwrap();

    let mut tree = FileTree::new(root);
    assert_eq!(tree.selected_index(), 0);
    assert!(!tree.move_up());
    assert!(tree.move_down());
    assert_eq!(tree.selected_index(), 1);
    assert!(!tree.move_down());
    assert!(tree.move_up());
    assert_eq!(tree.selected_index(), 0);

    // Non-dir toggle/expand returns false
    assert!(!tree.toggle_expand(1));
    assert!(!tree.expand(1));
    assert!(!tree.collapse_or_parent(1)); // depth 0 file has no parent

    // Expand `a`, select `root.txt`, refresh after creating `new_file.txt`
    assert!(tree.expand(0));
    let root_txt_idx = tree
        .rows()
        .iter()
        .position(|r| r.name == "root.txt")
        .unwrap();
    tree.select(root_txt_idx);
    fs::write(root.join("new_file.txt"), "").unwrap();
    tree.refresh();
    // `a` stayed expanded and selection stayed on `root.txt`
    assert!(tree.rows()[0].is_expanded);
    assert_eq!(tree.selected_row().unwrap().name, "root.txt");

    // Reveal deeply nested file
    assert!(tree.reveal_path(&root.join("a/b/leaf.rs")));
    let leaf_idx = tree.selected_index();
    assert_eq!(tree.rows()[leaf_idx].name, "leaf.rs");
    assert_eq!(tree.rows()[leaf_idx].depth, 2);

    // collapse_or_parent from leaf jumps to parent `b`, then collapses `b`, then jumps to `a`, then collapses `a`
    assert!(tree.collapse_or_parent(leaf_idx));
    let b_idx = tree.selected_index();
    assert_eq!(tree.rows()[b_idx].name, "b");
    assert!(tree.rows()[b_idx].is_expanded);

    assert!(tree.collapse_or_parent(b_idx));
    assert_eq!(tree.rows()[b_idx].name, "b");
    assert!(!tree.rows()[b_idx].is_expanded);

    assert!(tree.collapse_or_parent(b_idx));
    assert_eq!(tree.selected_index(), 0);
    assert_eq!(tree.rows()[0].name, "a");

    // Scroll helpers
    tree.set_scroll_offset(10);
    tree.clamp_scroll(2);
    assert!(tree.scroll_offset() <= tree.rows().len().saturating_sub(2));
    tree.select(tree.rows().len() - 1);
    tree.ensure_selected_visible(2);
    assert!(tree.selected_index() >= tree.scroll_offset());
    assert!(tree.selected_index() < tree.scroll_offset() + 2);
    tree.scroll_by(-10, 2);
    assert_eq!(tree.scroll_offset(), 0);

    // Outside root reveal returns false
    assert!(!tree.reveal_path(Path::new("/definitely/outside/workspace/file.rs")));

    // Non-existent root yields empty tree safely
    let empty = FileTree::new(root.join("does_not_exist"));
    assert!(empty.rows().is_empty());
    assert!(empty.selected_row().is_none());
}

#[cfg(unix)]
#[test]
fn file_tree_reveal_works_across_symlink_and_unexpanded_unreadable_dir() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::fs::symlink;

    let dir = TempDirGuard::new("ft_symlink");
    let real_root = dir.path.join("real");
    let link_root = dir.path.join("link");
    fs::create_dir_all(real_root.join("sub/inner")).unwrap();
    fs::create_dir_all(real_root.join("locked_unexpanded")).unwrap();
    fs::write(real_root.join("sub/inner/target.rs"), "").unwrap();
    fs::write(real_root.join("locked_unexpanded/secret.rs"), "").unwrap();
    symlink(&real_root, &link_root).unwrap();

    // Lock an unexpanded subdir with 0o000; lazy FileTree must still initialize cleanly
    let locked_path = real_root.join("locked_unexpanded");
    fs::set_permissions(&locked_path, fs::Permissions::from_mode(0o000)).unwrap();

    let mut tree = FileTree::new(&link_root);
    assert!(tree.rows().iter().any(|r| r.name == "locked_unexpanded"));
    assert!(!tree.rows().iter().any(|r| r.name == "secret.rs"));

    // Reveal real_root/sub/inner/target.rs in tree rooted at link_root
    assert!(tree.reveal_path(&real_root.join("sub/inner/target.rs")));
    assert_eq!(tree.selected_row().unwrap().name, "target.rs");

    fs::set_permissions(&locked_path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn commands_catalog_and_fuzzy_matcher() {
    let cmds = builtin_commands();
    assert_eq!(cmds.len(), all_command_ids().len());

    let mut ids = std::collections::HashSet::new();
    for entry in cmds {
        assert!(ids.insert(entry.id), "duplicate command id: {:?}", entry.id);
        assert!(!entry.label.is_empty());
        assert_eq!(CommandId::from_id_str(entry.id.as_str()), Some(entry.id));
    }

    let mut matcher = CommandMatcher::new();
    let all = matcher.search("   ");
    assert_eq!(all.len(), cmds.len());
    assert!(all.iter().all(|m| m.score == 0));
    assert_eq!(all[0].entry.id, CommandId::FileSave);
    assert_eq!(all.last().unwrap().entry.id, CommandId::AppQuit);

    let save_matches = matcher.search("save");
    assert!(!save_matches.is_empty());
    assert_eq!(save_matches[0].entry.id, CommandId::FileSave);
    assert_eq!(save_matches[0].entry.shortcut_hint, Some("Ctrl+S"));

    let config_matches = matcher.search("config");
    let config_ids: Vec<CommandId> = config_matches.iter().map(|m| m.entry.id).collect();
    assert!(config_ids.contains(&CommandId::ConfigOpen));
    assert!(config_ids.contains(&CommandId::ConfigReload));

    let none_matches = matcher.search("zzzz_nonexistent_command");
    assert!(none_matches.is_empty());
}

#[test]
fn file_tree_multi_root_add_and_reveal() {
    let base = std::env::temp_dir().join(format!("lumen_multi_root_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let r1 = base.join("app_one");
    let r2 = base.join("app_two");
    fs::create_dir_all(&r1).unwrap();
    fs::create_dir_all(r2.join("nested")).unwrap();
    fs::write(r1.join("a.txt"), "a").unwrap();
    fs::write(r2.join("nested/b.txt"), "b").unwrap();

    let mut tree = FileTree::new(&r1);
    assert!(tree.extra_roots().is_empty());
    assert_eq!(tree.rows().len(), 1);
    assert_eq!(tree.rows()[0].name, "a.txt");

    assert!(tree.add_root(&r2));
    assert!(!tree.add_root(&r2));
    assert!(!tree.add_root(&r1));
    assert_eq!(tree.extra_roots().len(), 1);
    assert_eq!(tree.rows()[0].name, "app_one");
    assert_eq!(tree.rows()[0].depth, 0);
    assert!(
        tree.rows()
            .iter()
            .any(|r| r.name == "app_two" && r.depth == 0)
    );

    let target = r2.join("nested/b.txt");
    assert!(tree.reveal_path(&target));
    assert_eq!(tree.selected_row().unwrap().name, "b.txt");

    let _ = fs::remove_dir_all(&base);
}
