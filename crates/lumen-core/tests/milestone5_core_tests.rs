use std::time::{Duration, Instant};

use lumen_core::{Document, EditOp, Language, UndoHistory};

#[test]
fn undo_history_coalesces_typing_within_window_and_breaks_on_whitespace() {
    let mut history = UndoHistory::new();
    let t0 = Instant::now();

    // Type "hi" within 100ms -> coalesced into 1 transaction
    history.record_at(
        vec![EditOp {
            pos_char: 0,
            text: "h".to_string(),
            is_insert: true,
        }],
        0,
        1,
        None,
        None,
        true,
        t0,
    );
    history.record_at(
        vec![EditOp {
            pos_char: 1,
            text: "i".to_string(),
            is_insert: true,
        }],
        1,
        2,
        None,
        None,
        true,
        t0 + Duration::from_millis(100),
    );
    assert_eq!(history.undo_len(), 1);

    // Space breaks coalescing
    history.record_at(
        vec![EditOp {
            pos_char: 2,
            text: " ".to_string(),
            is_insert: true,
        }],
        2,
        3,
        None,
        None,
        true,
        t0 + Duration::from_millis(150),
    );
    assert_eq!(history.undo_len(), 2);

    // "a" after space starts a new transaction
    history.record_at(
        vec![EditOp {
            pos_char: 3,
            text: "a".to_string(),
            is_insert: true,
        }],
        3,
        4,
        None,
        None,
        true,
        t0 + Duration::from_millis(200),
    );
    assert_eq!(history.undo_len(), 3);

    // "b" after >500ms does NOT coalesce with "a"
    history.record_at(
        vec![EditOp {
            pos_char: 4,
            text: "b".to_string(),
            is_insert: true,
        }],
        4,
        5,
        None,
        None,
        true,
        t0 + Duration::from_millis(800),
    );
    assert_eq!(history.undo_len(), 4);
}

#[test]
fn undo_history_bounded_to_1000_transactions() {
    let mut history = UndoHistory::new();
    let t0 = Instant::now();
    for i in 0..1050usize {
        history.record_at(
            vec![EditOp {
                pos_char: i,
                text: "x".to_string(),
                is_insert: true,
            }],
            i,
            i + 1,
            None,
            None,
            false,
            t0,
        );
    }
    assert_eq!(history.undo_len(), 1000);
}

#[test]
fn dirty_flag_resets_on_undo_and_redo_to_saved_state() {
    let temp_dir = std::env::temp_dir();
    let file_path = temp_dir.join(format!("lumen_m5_dirty_{}.txt", std::process::id()));
    std::fs::write(&file_path, "base").unwrap();

    let mut doc = Document::open_file(&file_path).unwrap();
    assert!(!doc.is_dirty());

    doc.set_cursor_line_col(0, 4);
    doc.paste_str("1");
    assert!(doc.is_dirty());
    assert_eq!(doc.text(), "base1");

    // Undo back to saved state -> clean
    assert!(doc.undo());
    assert_eq!(doc.text(), "base");
    assert!(!doc.is_dirty());

    // Redo away from saved state -> dirty
    assert!(doc.redo());
    assert_eq!(doc.text(), "base1");
    assert!(doc.is_dirty());

    // Save at "base1"
    doc.save_file().unwrap();
    assert!(!doc.is_dirty());

    // Edit again -> dirty
    doc.paste_str("2");
    assert!(doc.is_dirty());
    assert_eq!(doc.text(), "base12");

    // Undo back to "base1" (saved) -> clean
    assert!(doc.undo());
    assert_eq!(doc.text(), "base1");
    assert!(!doc.is_dirty());

    // Undo past saved state to "base" -> dirty
    assert!(doc.undo());
    assert_eq!(doc.text(), "base");
    assert!(doc.is_dirty());

    // New edit truncates redo stack containing saved state -> stays dirty
    doc.paste_str("X");
    assert!(!doc.redo());
    assert!(doc.is_dirty());

    let _ = std::fs::remove_file(&file_path);
}

#[test]
fn selection_replace_delete_cut_and_undo_redo_are_single_transactions() {
    let mut doc = Document::from_text("hello world");
    doc.set_cursor_char(0, false);
    for _ in 0..5 {
        doc.move_right_with_selection(true);
    }
    assert_eq!(doc.selection_range(), Some((0, 5)));
    assert_eq!(doc.selected_text().as_deref(), Some("hello"));

    // Replace selection via insert_str as one transaction
    doc.insert_str("hi");
    assert_eq!(doc.text(), "hi world");
    assert_eq!(doc.selection_range(), None);
    assert_eq!(doc.cursor_char(), 2);

    // Single undo restores "hello world" AND the selection
    assert!(doc.undo());
    assert_eq!(doc.text(), "hello world");
    assert_eq!(doc.selection_range(), Some((0, 5)));

    // Single redo reapplies replacement
    assert!(doc.redo());
    assert_eq!(doc.text(), "hi world");
    assert_eq!(doc.selection_range(), None);

    // Select "world" and cut_selection
    doc.set_cursor_char(3, false);
    doc.move_end_with_selection(true);
    assert_eq!(doc.selected_text().as_deref(), Some("world"));
    assert_eq!(doc.cut_selection().as_deref(), Some("world"));
    assert_eq!(doc.text(), "hi ");
    assert_eq!(doc.selection_range(), None);

    assert!(doc.undo());
    assert_eq!(doc.text(), "hi world");
    assert_eq!(doc.selection_range(), Some((3, 8)));
}

#[test]
fn crlf_normalization_in_paste_and_utf8_word_selection() {
    let mut doc = Document::from_text("aé_中_1 rest");
    doc.select_word_at(2);
    assert_eq!(doc.selected_text().as_deref(), Some("aé_中_1"));

    doc.paste_str("one\r\ntwo\rthree");
    assert_eq!(doc.text(), "one\ntwo\nthree rest");
    assert!(!doc.text().contains('\r'));

    assert!(doc.undo());
    assert_eq!(doc.text(), "aé_中_1 rest");
    assert_eq!(doc.selected_text().as_deref(), Some("aé_中_1"));
}

#[test]
fn movement_with_selection_and_select_all() {
    let mut doc = Document::from_text("abc\ndef");
    doc.select_all();
    assert_eq!(doc.selection_range(), Some((0, 7)));
    assert_eq!(doc.selected_text().as_deref(), Some("abc\ndef"));

    // Moving left without extend collapses to start of selection
    doc.move_left_with_selection(false);
    assert_eq!(doc.selection_range(), None);
    assert_eq!(doc.cursor_char(), 0);

    // Shift+End selects first line
    doc.move_end_with_selection(true);
    assert_eq!(doc.selected_text().as_deref(), Some("abc"));

    // Shift+Down extends to end of second line
    doc.move_down_with_selection(true);
    assert_eq!(doc.selected_text().as_deref(), Some("abc\ndef"));

    // Shift+Home moves cursor to start of line 1 (char 4)
    doc.move_home_with_selection(true);
    assert_eq!(doc.selected_text().as_deref(), Some("abc\n"));
}

#[test]
fn tree_sitter_stays_in_sync_across_undo_redo_cut_and_paste() {
    let mut doc =
        Document::from_text_with_language("fn main() {\n    let x = 1;\n}\n", Language::Rust);
    let initial_parses = doc.parse_stats().incremental_parses;

    doc.set_cursor_line_col(1, 12);
    doc.move_right_with_selection(true); // selects "1"
    doc.paste_str("42\r\n");
    assert!(doc.parse_stats().incremental_parses > initial_parses);
    assert_eq!(
        doc.tree()
            .unwrap()
            .root_node()
            .utf8_text(doc.text().as_bytes())
            .unwrap(),
        doc.text()
    );

    assert!(doc.undo());
    assert_eq!(
        doc.tree()
            .unwrap()
            .root_node()
            .utf8_text(doc.text().as_bytes())
            .unwrap(),
        doc.text()
    );

    assert!(doc.redo());
    assert_eq!(
        doc.tree()
            .unwrap()
            .root_node()
            .utf8_text(doc.text().as_bytes())
            .unwrap(),
        doc.text()
    );
}
