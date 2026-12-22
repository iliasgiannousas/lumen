use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_ui::{
    ConfirmModalLayout, ConfirmModalState, DragOverlayLayout, DragOverlayState,
    MAX_LISTED_DIRTY_FILES, PathInputLayout, PathInputMode, PathInputState, PendingConfirmAction,
};

fn temp_dir(prefix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("lumen_ui_m15_{prefix}_{}_{id}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn drag_overlay_labels_and_deduplication() {
    let mut overlay = DragOverlayState::new();
    assert!(!overlay.is_active());

    overlay.push_hovered(PathBuf::from("/tmp/a.rs"));
    assert!(overlay.is_active());
    assert_eq!(overlay.label(), "Drop to open file or folder");

    // Duplicate path ignored.
    overlay.push_hovered(PathBuf::from("/tmp/a.rs"));
    assert_eq!(overlay.hovered_paths.len(), 1);
    assert_eq!(overlay.label(), "Drop to open file or folder");

    overlay.push_hovered(PathBuf::from("/tmp/b.rs"));
    assert_eq!(overlay.label(), "Drop 2 items to open");

    overlay.clear();
    assert!(!overlay.is_active());
}

#[test]
fn confirm_modal_caps_listed_dirty_files_at_five() {
    let dirty: Vec<String> = (1..=8).map(|i| format!("file_{i}.rs")).collect();
    let modal = ConfirmModalState::new(
        PendingConfirmAction::Quit,
        "Save 8 unsaved file(s)?".to_string(),
        dirty,
    );
    assert_eq!(modal.dirty_files.len(), MAX_LISTED_DIRTY_FILES);
    assert_eq!(modal.overflow_count, 3);
    let lines = modal.display_lines();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[5], "+ 3 more");
    assert!(modal.hints_text().contains("Save"));
    assert!(modal.hints_text().contains("Discard"));
    assert!(modal.hints_text().contains("Cancel"));
}

#[test]
fn path_input_validates_save_as_and_open_folder() {
    let dir = temp_dir("path_input");
    let existing_file = dir.join("hello.rs");
    fs::write(&existing_file, "fn main() {}").unwrap();

    let mut save_as = PathInputState::new(
        PathInputMode::SaveAs {
            buffer_id: lumen_core::BufferId(1),
            close_after_save: false,
            quit_after_save: false,
            switch_workspace_after: None,
        },
        String::new(),
        dir.clone(),
    );
    assert!(save_as.error.is_some());

    save_as.insert_text("new_file.rs");
    assert!(save_as.error.is_none());
    assert_eq!(save_as.resolve_path(), dir.join("new_file.rs"));

    save_as.clear();
    save_as.insert_text(&dir.to_string_lossy());
    assert_eq!(
        save_as.error.as_deref(),
        Some("Path is an existing directory")
    );

    save_as.clear();
    save_as.insert_text("missing_dir/file.rs");
    assert_eq!(
        save_as.error.as_deref(),
        Some("Parent directory does not exist")
    );

    let mut open_folder = PathInputState::new(
        PathInputMode::OpenFolder,
        existing_file.to_string_lossy().into_owned(),
        dir.clone(),
    );
    assert_eq!(
        open_folder.error.as_deref(),
        Some("Path is not a directory")
    );

    open_folder.clear();
    open_folder.insert_text(&dir.to_string_lossy());
    assert!(open_folder.error.is_none());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn modal_layouts_produce_valid_geometry() {
    let drag = DragOverlayLayout::compute(1280.0, 720.0, 1.5);
    assert!(drag.veil_rect_px[2] > 0.0 && drag.veil_rect_px[3] > 0.0);
    assert!(drag.border_top_px[3] >= 2.0);
    assert!(drag.pill_rect_px[2] > 0.0);

    let confirm = ConfirmModalLayout::compute(1280.0, 720.0, 1.0, 4);
    assert!(confirm.panel_rect_px[2] > 0.0 && confirm.panel_rect_px[3] > 0.0);
    assert_eq!(confirm.top_accent_rect_px[3], 2.0);

    let input = PathInputLayout::compute(1280.0, 720.0, 2.0);
    assert!(input.panel_rect_px[2] > 0.0 && input.panel_rect_px[3] > 0.0);
    assert!(input.max_text_w_px > 0.0);
}
