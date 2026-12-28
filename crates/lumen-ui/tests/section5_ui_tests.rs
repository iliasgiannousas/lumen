use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::file_tree::{FileTree, GitIgnoreMode};
use lumen_core::git::{GitFileStatusKind, git_badge_for_status};
use lumen_core::recent_workspaces::RecentWorkspaceEntry;
use lumen_core::{LumenConfig, load_config_from_path, load_merged_config_from_paths};
use lumen_ui::editor_view::EditorView;
use lumen_ui::file_icons::file_icon_for_path;
use lumen_ui::palette::PaletteMode;
use lumen_ui::recent_workspaces_ui::{
    RecentWorkspacesAction, RecentWorkspacesHitTarget, RecentWorkspacesState,
};
use lumen_ui::settings_panel::{
    SettingsCategory, SettingsHitTarget, SettingsPageLayout, SettingsPageState, SettingsScope,
};
use lumen_ui::sidebar::{SidebarLayout, SidebarRichHitTarget, SidebarRichOptions};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_s5_ui_{prefix}_{pid}_{id}"));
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
fn recent_workspaces_ui_search_navigation_actions_and_layout() {
    let dir = TempDirGuard::new("rw_ui");
    let existing_a = dir.path.join("lumen-editor");
    let existing_b = dir.path.join("rust-tools");
    let missing_c = dir.path.join("deleted-project");
    fs::create_dir_all(&existing_a).unwrap();
    fs::create_dir_all(&existing_b).unwrap();

    let entries = vec![
        RecentWorkspaceEntry {
            path: existing_a.clone(),
            name: "lumen-editor".to_string(),
            pinned: true,
            last_opened_unix_ms: 300,
        },
        RecentWorkspaceEntry {
            path: existing_b.clone(),
            name: "rust-tools".to_string(),
            pinned: false,
            last_opened_unix_ms: 200,
        },
        RecentWorkspaceEntry {
            path: missing_c.clone(),
            name: "deleted-project".to_string(),
            pinned: false,
            last_opened_unix_ms: 100,
        },
    ];

    let mut state = RecentWorkspacesState::new();
    assert_eq!(state.palette_mode(), PaletteMode::RecentWorkspaces);
    assert!(!state.is_open());

    state.open(entries);
    assert!(state.is_open());
    assert_eq!(state.match_count(), 3);

    // Layout before filtering shows pinned star and (missing) badge
    let layout = state.layout(1280.0, 720.0, 1.0).unwrap();
    assert_eq!(layout.rows.len(), 3);
    assert!(layout.rows[0].pinned);
    assert!(layout.rows[0].display_text.contains('★'));
    assert!(!layout.rows[2].exists);
    assert!(layout.rows[2].display_text.contains("(missing)"));

    // Hit test pin button on row 1
    let pin_btn = layout.rows[1].pin_rect_px;
    let hit = layout.hit_test(pin_btn[0] + 4.0, pin_btn[1] + 4.0);
    assert_eq!(hit, Some(RecentWorkspacesHitTarget::PinButton(1)));
    assert_eq!(
        state.trigger_hit(hit.unwrap()),
        RecentWorkspacesAction::TogglePin(existing_b.clone())
    );

    // Hit test remove button on row 2
    let rem_btn = layout.rows[2].remove_rect_px;
    let hit_rem = layout.hit_test(rem_btn[0] + 4.0, rem_btn[1] + 4.0);
    assert_eq!(hit_rem, Some(RecentWorkspacesHitTarget::RemoveButton(2)));
    assert_eq!(
        state.trigger_hit(hit_rem.unwrap()),
        RecentWorkspacesAction::Remove(missing_c.clone())
    );

    // Filter with fuzzy query
    assert_eq!(
        state.handle_text("rust-tools"),
        RecentWorkspacesAction::Redraw
    );
    assert_eq!(state.match_count(), 1);
    assert_eq!(state.selected_entry().unwrap().name, "rust-tools");

    assert_eq!(
        state.handle_enter(),
        RecentWorkspacesAction::OpenWorkspace(existing_b)
    );
    assert!(!state.is_open());
}

#[test]
fn sidebar_compute_rich_renders_icons_git_badges_dimming_filter_and_drop_target() {
    let dir = TempDirGuard::new("sb_rich");
    let root = &dir.path;
    fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    let main_rs = root.join("main.rs");
    let ignored_log = root.join("ignored.log");
    let sub_ts = root.join("sub/app.ts");
    fs::write(&main_rs, "fn main() {}").unwrap();
    fs::write(&ignored_log, "log").unwrap();
    fs::write(&sub_ts, "export const x = 1;").unwrap();

    let mut tree = FileTree::new(root);
    tree.set_gitignore_mode(GitIgnoreMode::Dim);
    let sub_idx = tree.rows().iter().position(|r| r.name == "sub").unwrap();
    tree.expand(sub_idx);

    let mut git_statuses = HashMap::new();
    git_statuses.insert(main_rs.clone(), GitFileStatusKind::Modified);
    git_statuses.insert(sub_ts.clone(), GitFileStatusKind::Added);

    let mut view = EditorView::new(1280, 720, 1.0);
    view.set_sidebar(true, 260.0);
    let metrics = view.metrics(100);
    let content_top = metrics.editor_top_y_px + 24.0;

    let sub_dir = root.join("sub");
    let rich = SidebarLayout::compute_rich(
        &tree,
        &metrics,
        &SidebarRichOptions {
            active_file: Some(&main_rs),
            content_top_y_px: content_top,
            show_file_icons: true,
            filter_active: true,
            git_statuses: Some(&git_statuses),
            drop_target_path: Some(&sub_dir),
        },
    )
    .unwrap();

    let filter_bar = rich.filter_bar.as_ref().expect("filter bar visible");
    assert!(filter_bar.visible);
    assert!(rich.tree_top_y_px > filter_bar.border_rect_px[1] + filter_bar.border_rect_px[3]);

    // Hit test filter bar
    assert_eq!(
        rich.hit_test(
            filter_bar.border_rect_px[0] + 6.0,
            filter_bar.border_rect_px[1] + 6.0
        ),
        Some(SidebarRichHitTarget::FilterBar)
    );

    let main_row = rich.rows.iter().find(|r| r.base.name == "main.rs").unwrap();
    assert_eq!(main_row.icon, file_icon_for_path(&main_rs, false));
    assert!(main_row.icon_rect_px.is_some());
    assert_eq!(
        main_row.git_badge,
        Some(git_badge_for_status(GitFileStatusKind::Modified))
    );
    assert!(main_row.git_badge_origin_px.is_some());
    assert!(!main_row.is_dimmed);

    let log_row = rich
        .rows
        .iter()
        .find(|r| r.base.name == "ignored.log")
        .unwrap();
    assert!(log_row.is_ignored);
    assert!(log_row.is_dimmed);

    let sub_row = rich.rows.iter().find(|r| r.base.name == "sub").unwrap();
    assert!(sub_row.is_drop_target);
    assert!(sub_row.drop_indicator_rect_px.is_some());
    assert_eq!(
        rich.hit_test(
            sub_row.base.rect_px[0] + 10.0,
            sub_row.base.rect_px[1] + 4.0
        ),
        Some(SidebarRichHitTarget::Row(sub_row.base.index))
    );

    // In Show mode, ignored row is still flagged is_ignored but NOT dimmed
    tree.set_gitignore_mode(GitIgnoreMode::Show);
    let rich_show = SidebarLayout::compute_rich(
        &tree,
        &metrics,
        &SidebarRichOptions {
            active_file: None,
            content_top_y_px: content_top,
            show_file_icons: true,
            filter_active: false,
            git_statuses: None,
            drop_target_path: None,
        },
    )
    .unwrap();
    let log_show = rich_show
        .rows
        .iter()
        .find(|r| r.base.name == "ignored.log")
        .unwrap();
    assert!(log_show.is_ignored);
    assert!(!log_show.is_dimmed);
}

#[test]
fn settings_panel_categories_search_edit_reset_save_and_trust_boundaries() {
    let dir = TempDirGuard::new("settings");
    let global_cfg_path = dir.path.join("config.toml");
    let ws_root = dir.path.join("workspace");
    fs::create_dir_all(&ws_root).unwrap();

    let mut state = SettingsPageState::new(LumenConfig::default(), Some(ws_root.clone()), false);

    // All 7 categories have descriptors
    for cat in SettingsCategory::ALL {
        state.select_category(Some(cat));
        assert!(
            state.visible_count() > 0,
            "category {:?} should have settings",
            cat
        );
    }

    // Search filters across categories
    state.select_category(None);
    state.set_search_query("tab_size");
    assert!(
        state
            .visible_descriptors()
            .iter()
            .any(|d| d.key == "editor.tab_size")
    );

    // Edit and save in Global scope
    state.step_value("editor.tab_size", -2).unwrap();
    assert_eq!(state.config().editor.tab_size, 2);
    assert!(state.is_dirty());

    state.set_search_query("");
    state.toggle_bool("editor.word_wrap").unwrap();
    assert!(state.config().editor.word_wrap);

    state.begin_edit("theme.accent").unwrap();
    state.edit_insert("#38BDF8");
    state.commit_edit().unwrap();
    assert_eq!(state.config().theme.accent.as_deref(), Some("#38BDF8"));

    state
        .save_to_paths(Some(&global_cfg_path), Some(&ws_root))
        .unwrap();
    assert!(!state.is_dirty());
    let (loaded_global, warn) = load_config_from_path(&global_cfg_path);
    assert!(warn.is_none());
    assert_eq!(loaded_global.editor.tab_size, 2);
    assert!(loaded_global.editor.word_wrap);
    assert_eq!(loaded_global.theme.accent.as_deref(), Some("#38BDF8"));

    // Reset setting to default
    state.reset_setting_to_default("editor.tab_size").unwrap();
    assert_eq!(state.config().editor.tab_size, 4);
    state
        .save_to_paths(Some(&global_cfg_path), Some(&ws_root))
        .unwrap();

    // Workspace scope while UNTRUSTED enforces trust boundary
    assert!(state.set_scope(SettingsScope::Workspace));
    assert!(state.is_setting_locked("terminal.shell"));
    assert!(state.is_setting_locked("terminal.auto_start"));
    assert!(state.is_setting_locked("lsp.auto_start"));
    assert!(state.is_setting_locked("lsp.rust_analyzer_path"));
    assert!(!state.is_setting_locked("editor.tab_size"));

    assert!(
        state
            .set_value_from_str("terminal.shell", "/bin/zsh")
            .is_err()
    );
    assert!(state.toggle_bool("lsp.auto_start").is_err());

    // Safe workspace setting saves cleanly without restricted keys
    state.set_value_from_str("editor.tab_size", "8").unwrap();
    let ws_cfg_path = state
        .save_to_paths(Some(&global_cfg_path), Some(&ws_root))
        .unwrap();
    assert!(ws_cfg_path.ends_with(".lumen/config.toml"));
    let merged_untrusted =
        load_merged_config_from_paths(Some(&global_cfg_path), Some(&ws_root), false);
    assert!(merged_untrusted.workspace_warning.is_none());
    assert!(merged_untrusted.restricted_keys.is_empty());
    assert_eq!(merged_untrusted.config.editor.tab_size, 8);

    // Trusting workspace unlocks restricted keys and allows saving them
    state.set_workspace_trusted(true);
    assert!(!state.is_setting_locked("terminal.shell"));
    state
        .set_value_from_str("terminal.shell", "/bin/zsh")
        .unwrap();
    state.set_value_from_str("lsp.auto_start", "true").unwrap();
    state
        .save_to_paths(Some(&global_cfg_path), Some(&ws_root))
        .unwrap();

    let merged_trusted =
        load_merged_config_from_paths(Some(&global_cfg_path), Some(&ws_root), true);
    assert_eq!(merged_trusted.config.terminal.shell, "/bin/zsh");
    assert!(merged_trusted.config.lsp.auto_start);

    // Layout & hit testing
    state.select_category(Some(SettingsCategory::Editor));
    let layout = SettingsPageLayout::compute(&state, [0.0, 28.0, 900.0, 660.0], 1.0).unwrap();
    assert!(!layout.rows.is_empty());
    assert_eq!(
        layout.hit_test(
            layout.scope_global_rect_px[0] + 5.0,
            layout.scope_global_rect_px[1] + 5.0
        ),
        Some(SettingsHitTarget::ScopeGlobal)
    );
    assert_eq!(
        layout.hit_test(
            layout.save_button_rect_px[0] + 5.0,
            layout.save_button_rect_px[1] + 5.0
        ),
        Some(SettingsHitTarget::SaveButton)
    );
    let first_row = &layout.rows[0];
    let inc = first_row.increment_rect_px.unwrap();
    assert_eq!(
        layout.hit_test(inc[0] + 4.0, inc[1] + 4.0),
        Some(SettingsHitTarget::Increment(first_row.index))
    );
}

#[test]
fn settings_panel_workspace_save_preserves_overrides_defaults_and_extra_sections() {
    let dir = TempDirGuard::new("settings_ws_merge");
    let global_cfg_path = dir.path.join("global.toml");
    let ws_root = dir.path.join("ws");
    let ws_cfg_path = lumen_core::workspace_config_path(&ws_root);
    fs::create_dir_all(ws_cfg_path.parent().unwrap()).unwrap();

    // Global sets word_wrap = true; workspace explicitly overrides tab_size = 2,
    // explicitly sets word_wrap = false (matching LumenConfig::default()), and has [search].
    fs::write(&global_cfg_path, "[editor]\nword_wrap = true\n").unwrap();
    fs::write(
        &ws_cfg_path,
        "[editor]\ntab_size = 2\nword_wrap = false\n\n[search]\ncase_sensitive = true\n",
    )
    .unwrap();

    let merged = load_merged_config_from_paths(Some(&global_cfg_path), Some(&ws_root), false);
    assert_eq!(merged.config.editor.tab_size, 2);
    assert!(!merged.config.editor.word_wrap);
    assert!(merged.config.search.case_sensitive);

    // Edit an unrelated setting in Workspace scope and save.
    let mut state = SettingsPageState::new(merged.config, Some(ws_root.clone()), false);
    assert!(state.set_scope(SettingsScope::Workspace));
    state
        .set_value_from_str("editor.insert_spaces", "false")
        .unwrap();
    state
        .save_to_paths(Some(&global_cfg_path), Some(&ws_root))
        .unwrap();

    let after_edit = load_merged_config_from_paths(Some(&global_cfg_path), Some(&ws_root), false);
    assert_eq!(after_edit.config.editor.tab_size, 2);
    assert!(!after_edit.config.editor.word_wrap);
    assert!(!after_edit.config.editor.insert_spaces);
    assert!(after_edit.config.search.case_sensitive);

    // Explicitly resetting `editor.tab_size` in Workspace scope removes its override cleanly.
    state.reset_setting_to_default("editor.tab_size").unwrap();
    state
        .save_to_paths(Some(&global_cfg_path), Some(&ws_root))
        .unwrap();

    let after_reset = load_merged_config_from_paths(Some(&global_cfg_path), Some(&ws_root), false);
    assert_eq!(after_reset.config.editor.tab_size, 4);
    assert!(!after_reset.config.editor.word_wrap);
    assert!(!after_reset.config.editor.insert_spaces);
    assert!(after_reset.config.search.case_sensitive);
}
