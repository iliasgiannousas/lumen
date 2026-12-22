use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::Document;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_core_{prefix}_{pid}_{id}"));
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

fn assert_never_between_crlf(doc: &Document) {
    let cursor = doc.cursor_char();
    let total = doc.len_chars();
    assert!(cursor <= total, "cursor {cursor} out of bounds {total}");
    if cursor > 0 && cursor < total {
        let prev = doc.rope().char(cursor - 1);
        let curr = doc.rope().char(cursor);
        assert!(
            !(prev == '\r' && curr == '\n'),
            "cursor {cursor} landed between \\r and \\n"
        );
    }
}

#[test]
fn empty_document_invariants_and_boundary_noops() {
    let mut doc = Document::new();
    let default_doc = Document::default();

    for d in [&doc, &default_doc] {
        assert!(d.is_empty());
        assert_eq!(d.len_lines(), 1);
        assert_eq!(d.len_chars(), 0);
        assert_eq!(d.cursor_char(), 0);
        assert_eq!(d.line_col(), (0, 0));
        assert_eq!(d.file_name(), "untitled");
        assert_eq!(d.path(), None);
        assert!(!d.is_dirty());
        assert_eq!(d.text(), "");
        assert_eq!(d.line_str(0).as_deref(), Some(""));
        assert_eq!(d.line_str(1), None);
        assert_eq!(d.line_len_chars(0), 0);
        assert_eq!(d.line_len_chars(1), 0);
    }

    // Boundary operations on an empty document are no-ops and do not mark dirty.
    doc.insert_str("");
    doc.backspace();
    doc.delete();
    doc.move_left();
    doc.move_right();
    doc.move_up();
    doc.move_down();
    doc.set_cursor_line_col(10, 10);

    assert!(doc.is_empty());
    assert_eq!(doc.len_lines(), 1);
    assert_eq!(doc.len_chars(), 0);
    assert_eq!(doc.cursor_char(), 0);
    assert_eq!(doc.line_col(), (0, 0));
    assert!(!doc.is_dirty());
}

#[test]
fn multibyte_utf8_cjk_accented_and_zwj_emoji_scalar_behavior() {
    // 'é' (2 bytes, 1 scalar), '中' (3 bytes, 1 scalar), '🦀' (4 bytes, 1 scalar),
    // '👨‍👩‍👧‍👦' (25 bytes, 7 scalars: 4 emoji + 3 ZWJ).
    let family = "👨‍👩‍👧‍👦";
    assert_eq!(family.chars().count(), 7);

    let initial = format!("é中🦀{family}!");
    let total_scalars = initial.chars().count();
    assert_eq!(total_scalars, 11);

    let mut doc = Document::from_text(&initial);
    assert_eq!(doc.len_chars(), 11);
    assert_eq!(doc.line_len_chars(0), 11);
    assert_eq!(doc.line_str(0).as_deref(), Some(initial.as_str()));

    // Traverse across every scalar from left to right and back.
    for expected_col in 0..=total_scalars {
        assert_eq!(doc.cursor_char(), expected_col);
        assert_eq!(doc.line_col(), (0, expected_col));
        doc.move_right();
    }
    // Past end stays clamped.
    assert_eq!(doc.cursor_char(), total_scalars);
    assert_eq!(doc.line_col(), (0, total_scalars));

    for expected_col in (0..=total_scalars).rev() {
        assert_eq!(doc.cursor_char(), expected_col);
        assert_eq!(doc.line_col(), (0, expected_col));
        doc.move_left();
    }
    assert_eq!(doc.cursor_char(), 0);

    // Insert multi-byte text between '中' and '🦀'.
    doc.set_cursor_line_col(0, 2);
    doc.insert_str("α文🚀");
    assert_eq!(doc.line_col(), (0, 5));
    assert_eq!(doc.cursor_char(), 5);
    assert_eq!(doc.text(), format!("é中α文🚀🦀{family}!"));

    // Backspace deletes scalar '🚀'.
    doc.backspace();
    assert_eq!(doc.line_col(), (0, 4));
    assert_eq!(doc.text(), format!("é中α文🦀{family}!"));

    // Delete removes scalar '🦀'.
    doc.delete();
    assert_eq!(doc.line_col(), (0, 4));
    assert_eq!(doc.text(), format!("é中α文{family}!"));

    // Delete through all 7 scalars of the ZWJ emoji sequence without panic.
    for _ in 0..7 {
        doc.delete();
    }
    assert_eq!(doc.text(), "é中α文!");
    assert_eq!(doc.line_col(), (0, 4));
}

#[test]
fn sticky_preferred_col_across_empty_short_long_lines_and_resets() {
    let mut doc = Document::from_text("0123456789\nab\n\n012345\n0123456789ab");

    // Start on line 0, col 8.
    doc.set_cursor_line_col(0, 8);
    assert_eq!(doc.line_col(), (0, 8));

    // Down to short line (len 2), empty line (len 0), medium line (len 6), long line (len 12).
    doc.move_down();
    assert_eq!(doc.line_col(), (1, 2));
    doc.move_down();
    assert_eq!(doc.line_col(), (2, 0));
    doc.move_down();
    assert_eq!(doc.line_col(), (3, 6));
    doc.move_down();
    assert_eq!(doc.line_col(), (4, 8));

    // Extra move_down at bottom line keeps position and preferred_col.
    doc.move_down();
    assert_eq!(doc.line_col(), (4, 8));

    // Moving back up preserves preferred_col == 8 across empty line.
    doc.move_up();
    assert_eq!(doc.line_col(), (3, 6));
    doc.move_up();
    assert_eq!(doc.line_col(), (2, 0));
    doc.move_up();
    assert_eq!(doc.line_col(), (1, 2));
    doc.move_up();
    assert_eq!(doc.line_col(), (0, 8));

    // Extra move_up at top line is a no-op.
    doc.move_up();
    assert_eq!(doc.line_col(), (0, 8));

    // Verify preferred_col resets on move_left, move_right, insert_str, and set_cursor_line_col.
    // 1) move_left resets preferred_col:
    doc.move_down(); // (1, 2) with preferred_col = 8
    doc.move_left(); // (1, 1), preferred_col cleared
    doc.move_down(); // (2, 0), preferred_col = 1
    doc.move_down(); // (3, 1)
    assert_eq!(doc.line_col(), (3, 1));

    // 2) move_right resets preferred_col:
    doc.set_cursor_line_col(0, 8);
    doc.move_down(); // (1, 2), preferred_col = 8
    doc.move_down(); // (2, 0), preferred_col = 8
    doc.move_right(); // moves onto line 3 col 0, preferred_col cleared
    assert_eq!(doc.line_col(), (3, 0));
    doc.move_down();
    assert_eq!(doc.line_col(), (4, 0));

    // 3) insert_str resets preferred_col:
    doc.set_cursor_line_col(0, 8);
    doc.move_down(); // (1, 2), preferred_col = 8
    doc.insert_str("XYZ"); // now at (1, 5), preferred_col cleared
    doc.move_down(); // (2, 0), preferred_col = 5
    doc.move_down(); // (3, 5)
    assert_eq!(doc.line_col(), (3, 5));

    // 4) empty insert_str does NOT clear preferred_col:
    doc.set_cursor_line_col(0, 8);
    doc.move_down(); // (1, 5) with preferred_col = 8
    doc.insert_str("");
    doc.move_up();
    assert_eq!(doc.line_col(), (0, 8));

    // 5) set_cursor_line_col resets preferred_col:
    doc.move_down(); // (1, 5), preferred_col = 8
    doc.set_cursor_line_col(1, 3); // preferred_col cleared
    doc.move_down(); // (2, 0), preferred_col = 3
    doc.move_down(); // (3, 3)
    assert_eq!(doc.line_col(), (3, 3));
}

#[test]
fn set_cursor_line_col_clamping() {
    let mut doc = Document::from_text("abc\r\nxy\n");
    assert_eq!(doc.len_lines(), 3);

    // Out-of-range col on line 0 clamps before CRLF.
    doc.set_cursor_line_col(0, 999);
    assert_eq!(doc.line_col(), (0, 3));
    assert_never_between_crlf(&doc);

    // Out-of-range col on line 1 clamps before LF.
    doc.set_cursor_line_col(1, 50);
    assert_eq!(doc.line_col(), (1, 2));

    // Out-of-range line clamps to last line and col clamps to that line's length.
    doc.set_cursor_line_col(100, 100);
    assert_eq!(doc.line_col(), (2, 0));

    // Empty trailing line has length 0.
    doc.set_cursor_line_col(2, 5);
    assert_eq!(doc.line_col(), (2, 0));
}

#[test]
fn crlf_lf_and_unicode_line_terminators() {
    let text = "L0\r\nL1\nL2\u{0085}L3\u{2028}L4\u{2029}L5\rL6";
    let mut doc = Document::from_text(text);

    let expected_lines = ["L0", "L1", "L2", "L3", "L4", "L5", "L6"];
    assert_eq!(doc.len_lines(), expected_lines.len());
    for (idx, expected) in expected_lines.iter().enumerate() {
        assert_eq!(doc.line_str(idx).as_deref(), Some(*expected));
        assert_eq!(doc.line_len_chars(idx), expected.chars().count());
    }
    assert_eq!(doc.line_str(expected_lines.len()), None);

    // Full rightwards sweep: cursor must never land between \r and \n.
    let mut positions = Vec::new();
    loop {
        assert_never_between_crlf(&doc);
        positions.push(doc.line_col());
        let before = doc.cursor_char();
        doc.move_right();
        if doc.cursor_char() == before {
            break;
        }
    }
    assert_eq!(doc.line_col(), (6, 2));
    // Verify CRLF jumped directly from (0, 2) to (1, 0).
    assert!(
        positions
            .windows(2)
            .any(|w| w[0] == (0, 2) && w[1] == (1, 0))
    );
    assert!(!positions.contains(&(0, 3)));

    // Full leftwards sweep: cursor must never land between \r and \n.
    let mut reverse_positions = Vec::new();
    loop {
        assert_never_between_crlf(&doc);
        reverse_positions.push(doc.line_col());
        let before = doc.cursor_char();
        doc.move_left();
        if doc.cursor_char() == before {
            break;
        }
    }
    assert_eq!(doc.line_col(), (0, 0));
    assert!(
        reverse_positions
            .windows(2)
            .any(|w| w[0] == (1, 0) && w[1] == (0, 2))
    );

    // Backspace at (1, 0) removes CRLF atomically.
    doc.set_cursor_line_col(1, 0);
    doc.backspace();
    assert_never_between_crlf(&doc);
    assert_eq!(doc.line_col(), (0, 2));
    assert_eq!(doc.line_str(0).as_deref(), Some("L0L1"));
    assert_eq!(doc.len_lines(), 6);

    // Re-insert CRLF, move to (0, 2), and delete removes CRLF atomically.
    doc.insert_str("\r\n");
    assert_eq!(doc.line_col(), (1, 0));
    doc.move_left();
    assert_eq!(doc.line_col(), (0, 2));
    assert_never_between_crlf(&doc);
    doc.delete();
    assert_never_between_crlf(&doc);
    assert_eq!(doc.line_str(0).as_deref(), Some("L0L1"));
    assert_eq!(doc.len_lines(), 6);

    // Delete on Unicode line terminator (\u{0085} after L2) joins L2 and L3.
    doc.set_cursor_line_col(1, 2); // end of L2
    doc.delete();
    assert_eq!(doc.line_str(1).as_deref(), Some("L2L3"));
    assert_eq!(doc.len_lines(), 5);
}

#[test]
fn file_io_open_save_save_as_dirty_and_errors() {
    let dir = TempDirGuard::new("io_tests");
    let valid_path = dir.path().join("sample.txt");
    let save_as_path = dir.path().join("saved_as.txt");
    let invalid_utf8_path = dir.path().join("invalid.bin");
    let missing_path = dir.path().join("does_not_exist.txt");

    // Saving an unnamed document fails with InvalidInput and keeps dirty state intact.
    let mut unnamed = Document::new();
    unnamed.insert_str("draft");
    assert!(unnamed.is_dirty());
    let err = unnamed.save_file().unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(unnamed.is_dirty());
    assert_eq!(unnamed.file_name(), "untitled");
    assert_eq!(unnamed.path(), None);

    // save_file_as writes contents, updates path/file_name, and clears dirty.
    unnamed.save_file_as(&save_as_path).unwrap();
    assert!(!unnamed.is_dirty());
    assert_eq!(unnamed.path(), Some(save_as_path.as_path()));
    assert_eq!(unnamed.file_name(), "saved_as.txt");
    assert_eq!(fs::read_to_string(&save_as_path).unwrap(), "draft");

    // Subsequent edit sets dirty, and save_file persists and clears dirty.
    unnamed.insert_str("\nmore");
    assert!(unnamed.is_dirty());
    unnamed.save_file().unwrap();
    assert!(!unnamed.is_dirty());
    assert_eq!(fs::read_to_string(&save_as_path).unwrap(), "draft\nmore");

    // open_file loads UTF-8 text cleanly with cursor at (0, 0) and dirty == false.
    fs::write(&valid_path, "hello\r\n🦀\n").unwrap();
    let mut opened = Document::open_file(&valid_path).unwrap();
    assert!(!opened.is_dirty());
    assert_eq!(opened.path(), Some(valid_path.as_path()));
    assert_eq!(opened.file_name(), "sample.txt");
    assert_eq!(opened.line_col(), (0, 0));
    assert_eq!(opened.text(), "hello\r\n🦀\n");
    assert_eq!(opened.len_lines(), 3);

    // Boundary no-ops do not dirty an opened document.
    opened.backspace();
    opened.move_left();
    assert!(!opened.is_dirty());

    // Actual edit marks dirty, save_file clears dirty.
    opened.delete();
    assert!(opened.is_dirty());
    opened.save_file().unwrap();
    assert!(!opened.is_dirty());
    assert_eq!(fs::read_to_string(&valid_path).unwrap(), "ello\r\n🦀\n");

    // Non-UTF-8 bytes return io::ErrorKind::InvalidData.
    fs::write(&invalid_utf8_path, [0xFF, 0xFE, 0x00, 0x80]).unwrap();
    let utf8_err = Document::open_file(&invalid_utf8_path).unwrap_err();
    assert_eq!(utf8_err.kind(), io::ErrorKind::InvalidData);

    // Missing file returns io::ErrorKind::NotFound.
    let missing_err = Document::open_file(&missing_path).unwrap_err();
    assert_eq!(missing_err.kind(), io::ErrorKind::NotFound);
}
