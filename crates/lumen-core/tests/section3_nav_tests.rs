use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::bookmarks::BookmarkStore;
use lumen_core::pane::{ClosedTabEntry, ClosedTabHistory, PaneTabState};
use lumen_core::session::{SavedFileBookmarks, SavedPanePins};
use lumen_core::symbols_fallback::{
    enclosing_breadcrumb, enclosing_symbols_at, extract_tree_sitter_outline, sticky_scroll_headers,
    sticky_scroll_headers_with_doc,
};
use lumen_core::{
    BufferManager, Document, Language, PaneState, SavedLayout, SavedPane, SessionState,
    builtin_commands, default_config_toml, load_session_from_path, save_session_to_path,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lumen_s3_nav_{prefix}_{}_{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn bookmark_store_toggle_shift_and_workspace_cycling() {
    let mut store = BookmarkStore::new();
    assert!(store.is_empty());

    let file_a = PathBuf::from("/tmp/ws/a.rs");
    let file_a_dot = PathBuf::from("/tmp/ws/./a.rs");
    let file_b = PathBuf::from("/tmp/ws/b.rs");

    assert!(store.toggle(&file_a, 15));
    assert!(store.toggle(&file_a_dot, 3));
    assert!(store.toggle(&file_a, 8));
    assert_eq!(store.bookmarks_for(&file_a), &[3, 8, 15]);
    assert!(store.has_bookmark(&file_a_dot, 8));
    assert!(!store.toggle(&file_a, 8));
    assert_eq!(store.bookmarks_for(&file_a), &[3, 15]);

    // In-file next/prev wrap around.
    assert_eq!(store.next_bookmark_in_file(&file_a, 0), Some(3));
    assert_eq!(store.next_bookmark_in_file(&file_a, 3), Some(15));
    assert_eq!(store.next_bookmark_in_file(&file_a, 15), Some(3));
    assert_eq!(store.prev_bookmark_in_file(&file_a, 3), Some(15));
    assert_eq!(store.prev_bookmark_in_file(&file_a, 15), Some(3));

    // Edit shifting: insert 4 lines at line 5 -> line 3 stays 3, line 15 becomes 19.
    store.shift_on_edit(&file_a, 5, 0, 4);
    assert_eq!(store.bookmarks_for(&file_a), &[3, 19]);

    // Delete 2 lines at line 5 -> line 19 becomes 17.
    store.shift_on_edit(&file_a, 5, 2, 0);
    assert_eq!(store.bookmarks_for(&file_a), &[3, 17]);

    // Multi-file cycling.
    let norm_a = lumen_core::normalize_path(&file_a);
    let norm_b = lumen_core::normalize_path(&file_b);
    store.add(&file_b, 10);
    store.add(&file_b, 20);
    assert_eq!(store.total_count(), 4);
    assert_eq!(
        store.next_bookmark(Some(&file_a), 3),
        Some((norm_a.clone(), 17))
    );
    assert_eq!(
        store.next_bookmark(Some(&file_a), 17),
        Some((norm_b.clone(), 10))
    );
    assert_eq!(
        store.next_bookmark(Some(&file_b), 20),
        Some((norm_a.clone(), 3))
    );
    assert_eq!(store.prev_bookmark(Some(&file_b), 10), Some((norm_a, 17)));
    assert_eq!(store.prev_bookmark(Some(&file_a), 3), Some((norm_b, 20)));

    // Clamp & clear.
    store.clamp_to_line_count(&file_b, 15);
    assert_eq!(store.bookmarks_for(&file_b), &[10, 14]);
    assert!(store.clear_file(&file_a));
    assert_eq!(store.file_count(), 1);
    store.clear_all();
    assert!(store.is_empty());
}

#[test]
fn tree_sitter_outline_enclosing_and_sticky_scroll_rust() {
    let src = "\
mod outer {
    pub struct Widget {
        id: usize,
    }

    impl Widget {
        pub fn compute(&self, val: usize) -> usize {
            let inner = val + 1;
            inner * 2
        }
    }
}
";
    let doc = Document::from_text_with_language(src, Language::Rust);
    let symbols = extract_tree_sitter_outline(&doc);
    let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"outer"));
    assert!(names.contains(&"Widget"));
    assert!(names.contains(&"impl Widget"));
    assert!(names.contains(&"compute"));

    // Inside `compute` body at line 7 ("let inner = val + 1;").
    let chain = enclosing_symbols_at(&symbols, 7, 12);
    let chain_names: Vec<&str> = chain.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(chain_names, vec!["outer", "impl Widget", "compute"]);
    assert_eq!(
        enclosing_breadcrumb(&symbols, 7, 12),
        Some("outer::impl Widget::compute".to_string())
    );

    // Sticky scroll at line 0 has no headers above it.
    assert!(sticky_scroll_headers(&symbols, 0, 5).is_empty());

    // Sticky scroll when first visible line is line 7 (inside `compute`).
    let headers = sticky_scroll_headers_with_doc(&doc, &symbols, 7, 5);
    assert_eq!(headers.len(), 3);
    assert_eq!(headers[0].line, 0);
    assert_eq!(headers[0].display_text, "mod outer {");
    assert_eq!(headers[1].line, 5);
    assert_eq!(headers[1].display_text.trim(), "impl Widget {");
    assert_eq!(headers[2].line, 6);
    assert!(headers[2].display_text.contains("pub fn compute"));

    // Respect max_lines cap.
    let capped = sticky_scroll_headers(&symbols, 7, 2);
    assert_eq!(capped.len(), 2);
}

#[test]
fn tree_sitter_outline_supports_python_typescript_go_and_markdown() {
    let py = Document::from_text_with_language(
        "class Greeter:\n    def hello(self):\n        return 1\n",
        Language::Python,
    );
    let py_syms = extract_tree_sitter_outline(&py);
    assert_eq!(py_syms.len(), 2);
    assert_eq!(py_syms[0].name, "Greeter");
    assert_eq!(py_syms[1].breadcrumb(), "Greeter::hello");

    let ts = Document::from_text_with_language(
        "interface Item { id: number }\nclass Repo {\n  get() {}\n}\nconst helper = () => 42;\n",
        Language::TypeScript,
    );
    let ts_syms = extract_tree_sitter_outline(&ts);
    let ts_names: Vec<&str> = ts_syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(ts_names, vec!["Item", "Repo", "get", "helper"]);

    let go = Document::from_text_with_language(
        "package main\ntype Svc struct{}\nfunc (s *Svc) Run() {}\nfunc main() {}\n",
        Language::Go,
    );
    let go_syms = extract_tree_sitter_outline(&go);
    let go_names: Vec<&str> = go_syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(go_names, vec!["Svc", "Run", "main"]);

    let md = Document::from_text_with_language("# Title\n## Section\n", Language::Markdown);
    let md_syms = extract_tree_sitter_outline(&md);
    let md_names: Vec<&str> = md_syms.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(md_names, vec!["Title", "Section"]);

    let plain = Document::from_text("hello");
    assert!(extract_tree_sitter_outline(&plain).is_empty());
}

#[test]
fn pane_pin_reorder_close_others_right_preview_and_closed_history() {
    let mut bm = BufferManager::from_document(Document::from_text("a"));
    let b1 = bm.buffer_ids()[0];
    let b2 = bm.new_document(Document::from_text("b"));
    let b3 = bm.new_document(Document::from_text("c"));
    let b4 = bm.new_document(Document::from_text("d"));
    let b5 = bm.new_document(Document::from_text("e"));

    let mut pane = PaneState::new(0, b1);
    let mut tab_state = PaneTabState::new();
    pane.open_permanent_tab(b2, &mut tab_state);
    pane.open_permanent_tab(b3, &mut tab_state);
    pane.open_permanent_tab(b4, &mut tab_state);
    assert_eq!(pane.tabs, vec![b1, b2, b3, b4]);
    assert_eq!(pane.active_tab, 3);

    // Pinning b3 moves it to index 0 (left pinned group), keeping active_tab on b4.
    assert_eq!(pane.toggle_pin_tab(2, &mut tab_state), Some(true));
    assert_eq!(pane.tabs, vec![b3, b1, b2, b4]);
    assert_eq!(pane.active_buffer_id(), b4);
    assert!(tab_state.is_pinned(b3));

    // Pinning b2 moves it to index 1 (end of pinned group).
    assert!(pane.pin_tab(2, &mut tab_state));
    assert_eq!(pane.tabs, vec![b3, b2, b1, b4]);

    // Pinned tab cannot move into unpinned region; unpinned cannot move into pinned region.
    assert!(pane.move_tab_with_state(0, 3, &mut tab_state));
    assert_eq!(pane.tabs, vec![b2, b3, b1, b4]); // clamped to pinned range 0..=1
    assert!(pane.move_tab_with_state(3, 0, &mut tab_state));
    assert_eq!(pane.tabs, vec![b2, b3, b4, b1]); // clamped to unpinned range 2..=3

    // Preview tab opens at end, replaces in-place on next preview, and promotes on demand.
    assert_eq!(pane.open_preview_tab(b5, &mut tab_state), None);
    assert_eq!(pane.tabs, vec![b2, b3, b4, b1, b5]);
    assert!(tab_state.is_preview(b5));
    let b6 = bm.new_document(Document::from_text("f"));
    assert_eq!(pane.open_preview_tab(b6, &mut tab_state), Some(b5));
    assert_eq!(pane.tabs, vec![b2, b3, b4, b1, b6]);
    assert!(tab_state.is_preview(b6));
    assert!(pane.promote_preview_tab(b6, &mut tab_state));
    assert!(!tab_state.is_preview(b6));

    // TabMeta reflects pin & preview state cleanly.
    let metas = pane.tab_metas_for(&bm, &tab_state);
    assert_eq!(metas.len(), 5);
    assert!(metas[0].is_pinned);
    assert!(metas[1].is_pinned);
    assert!(!metas[2].is_pinned);

    // Close tabs to right of index 2 (b4) keeps pinned + b4, closes b1 & b6.
    let closed_right = pane.close_tabs_to_right_respecting_pins(2, &mut tab_state);
    assert_eq!(closed_right, vec![b1, b6]);
    assert_eq!(pane.tabs, vec![b2, b3, b4]);

    // Close other tabs keeping b2 (pinned) closes unpinned b4 while keeping pinned b3.
    let closed_others = pane.close_other_tabs_respecting_pins(0, &mut tab_state);
    assert_eq!(closed_others, vec![b4]);
    assert_eq!(pane.tabs, vec![b2, b3]);

    // Unpinning moves tab to unpinned region.
    assert!(pane.unpin_tab(0, &mut tab_state));
    assert_eq!(pane.tabs, vec![b3, b2]);

    // ClosedTabHistory is LIFO and bounded.
    let mut history = ClosedTabHistory::with_capacity(2);
    history.push(ClosedTabEntry {
        path: Some(PathBuf::from("/tmp/1.rs")),
        title: "1.rs".to_string(),
        pane_id: 0,
        tab_index: 0,
        was_pinned: false,
        scroll_y: 10.0,
        cursor: 2,
    });
    history.push(ClosedTabEntry {
        path: Some(PathBuf::from("/tmp/2.rs")),
        title: "2.rs".to_string(),
        pane_id: 0,
        tab_index: 1,
        was_pinned: true,
        scroll_y: 20.0,
        cursor: 5,
    });
    history.push(ClosedTabEntry {
        path: Some(PathBuf::from("/tmp/3.rs")),
        title: "3.rs".to_string(),
        pane_id: 0,
        tab_index: 2,
        was_pinned: false,
        scroll_y: 30.0,
        cursor: 9,
    });
    assert_eq!(history.len(), 2);
    assert_eq!(history.pop().unwrap().title, "3.rs");
    assert_eq!(history.pop().unwrap().title, "2.rs");
    assert!(history.is_empty());
}

#[test]
fn session_persists_pinned_tabs_and_bookmarks_with_legacy_v1_compat() {
    let dir = TempDirGuard::new("session");
    let path = dir.path().join("session.json");

    let file_a = dir.path().join("a.rs");
    let file_b = dir.path().join("b.rs");
    let mut bm_store = BookmarkStore::new();
    bm_store.add(&file_a, 4);
    bm_store.add(&file_a, 12);
    bm_store.add(&file_b, 9);

    let state = SessionState::new(
        dir.path().to_path_buf(),
        SavedLayout::Single(SavedPane {
            tabs: vec![file_a.clone(), file_b.clone()],
            active_tab: 0,
            views: Vec::new(),
        }),
        true,
        Some(240.0),
    )
    .with_pinned_tabs(vec![SavedPanePins {
        pane_id: 1,
        tabs: vec![file_a.clone()],
    }])
    .with_bookmarks(&bm_store);

    save_session_to_path(&state, &path).unwrap();
    let loaded = load_session_from_path(&path).unwrap().unwrap();
    assert_eq!(
        loaded.pinned_tabs_for_pane(1),
        std::slice::from_ref(&file_a)
    );
    let restored_bm = loaded.to_bookmark_store();
    assert_eq!(restored_bm.bookmarks_for(&file_a), &[4, 12]);
    assert_eq!(restored_bm.bookmarks_for(&file_b), &[9]);
    assert_eq!(loaded.bookmarks.len(), 2);
    assert_eq!(
        loaded.bookmarks[0],
        SavedFileBookmarks {
            path: lumen_core::normalize_path(&file_a),
            lines: vec![4, 12],
        }
    );

    // Legacy v1 JSON without `pinned_tabs` or `bookmarks` loads cleanly.
    let mut val = serde_json::to_value(&state).unwrap();
    let obj = val.as_object_mut().unwrap();
    obj.remove("pinned_tabs");
    obj.remove("bookmarks");
    fs::write(&path, serde_json::to_string(&val).unwrap()).unwrap();
    let legacy = load_session_from_path(&path).unwrap().unwrap();
    assert!(legacy.pinned_tabs.is_empty());
    assert!(legacy.bookmarks.is_empty());
    assert!(legacy.to_bookmark_store().is_empty());
}

#[test]
fn hard_exclusion_zero_minimap_in_commands_and_config() {
    for cmd in builtin_commands() {
        assert!(
            !cmd.id.as_str().to_ascii_lowercase().contains("minimap")
                && !cmd.label.to_ascii_lowercase().contains("minimap"),
            "unexpected minimap command: {}",
            cmd.id.as_str()
        );
    }
    let toml = default_config_toml();
    assert!(!toml.to_ascii_lowercase().contains("minimap"));
}
