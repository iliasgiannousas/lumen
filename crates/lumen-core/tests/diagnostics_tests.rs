use std::path::{Path, PathBuf};

use lumen_core::{DiagnosticItem, DiagnosticSeverity, DiagnosticStore, Document, normalize_path};

fn item(
    line: usize,
    col_start: usize,
    col_end: usize,
    severity: DiagnosticSeverity,
    message: &str,
) -> DiagnosticItem {
    DiagnosticItem {
        line,
        col_start,
        col_end,
        severity,
        message: message.to_string(),
    }
}

#[test]
fn severity_ordering_prioritizes_errors_first() {
    assert!(DiagnosticSeverity::Error < DiagnosticSeverity::Warning);
    assert!(DiagnosticSeverity::Warning < DiagnosticSeverity::Info);
    assert!(DiagnosticSeverity::Info < DiagnosticSeverity::Hint);
}

#[test]
fn diagnostic_store_sorting_line_queries_and_counts() {
    let mut store = DiagnosticStore::new();
    let path_a = Path::new("/tmp/lumen_diag_test_nonexistent_a.rs");
    let path_b = Path::new("/tmp/lumen_diag_test_nonexistent_b.rs");

    assert!(store.for_path(path_a).is_empty());
    assert!(store.diagnostics_on_line(path_a, 0).is_empty());
    assert_eq!(store.first_on_line(path_a, 0), None);
    assert_eq!(store.total_error_count(), 0);
    assert_eq!(store.total_warning_count(), 0);
    assert_eq!(store.error_count_for_path(path_a), 0);

    // Insert unsorted items across multiple lines and severities.
    store.replace_for_path(
        path_a,
        vec![
            item(5, 0, 4, DiagnosticSeverity::Hint, "hint on line 5"),
            item(2, 1, 5, DiagnosticSeverity::Warning, "warn col 1"),
            item(2, 8, 12, DiagnosticSeverity::Error, "err col 8"),
            item(2, 3, 10, DiagnosticSeverity::Error, "err col 3..10"),
            item(2, 3, 6, DiagnosticSeverity::Error, "err col 3..6"),
            item(2, 0, 2, DiagnosticSeverity::Info, "info col 0"),
            item(
                0,
                0,
                usize::MAX,
                DiagnosticSeverity::Warning,
                "multiline warn",
            ),
        ],
    );

    store.replace_for_path(
        path_b,
        vec![
            item(1, 0, 2, DiagnosticSeverity::Error, "b error"),
            item(3, 0, 2, DiagnosticSeverity::Warning, "b warning"),
        ],
    );

    // Line 2 should be sorted by (severity, col_start, col_end):
    // Error (3..6), Error (3..10), Error (8..12), Warning (1..5), Info (0..2).
    let line2 = store.diagnostics_on_line(path_a, 2);
    assert_eq!(line2.len(), 5);
    assert_eq!(line2[0].message, "err col 3..6");
    assert_eq!(line2[1].message, "err col 3..10");
    assert_eq!(line2[2].message, "err col 8");
    assert_eq!(line2[3].message, "warn col 1");
    assert_eq!(line2[4].message, "info col 0");

    // `first_on_line` returns highest severity (Error), then earliest col_start/col_end.
    assert_eq!(
        store.first_on_line(path_a, 2).map(|d| d.message.as_str()),
        Some("err col 3..6")
    );
    assert_eq!(
        store.first_on_line(path_a, 0).map(|d| d.message.as_str()),
        Some("multiline warn")
    );
    assert_eq!(
        store.first_on_line(path_a, 5).map(|d| d.message.as_str()),
        Some("hint on line 5")
    );
    assert_eq!(store.first_on_line(path_a, 99), None);
    assert!(store.diagnostics_on_line(path_a, 1).is_empty());

    // Counts across paths.
    assert_eq!(store.error_count_for_path(path_a), 3);
    assert_eq!(store.error_count_for_path(path_b), 1);
    assert_eq!(store.total_error_count(), 4);
    assert_eq!(store.total_warning_count(), 3);

    // Replacing with empty Vec removes the entry and updates totals.
    store.replace_for_path(path_a, Vec::new());
    assert!(store.for_path(path_a).is_empty());
    assert_eq!(store.error_count_for_path(path_a), 0);
    assert_eq!(store.total_error_count(), 1);
    assert_eq!(store.total_warning_count(), 1);

    // Re-populate path_a and test `clear_path` vs `clear`.
    store.replace_for_path(
        path_a,
        vec![item(0, 0, 1, DiagnosticSeverity::Error, "a err")],
    );
    assert_eq!(store.total_error_count(), 2);

    store.clear_path(path_b);
    assert!(store.for_path(path_b).is_empty());
    assert_eq!(store.total_error_count(), 1);
    assert_eq!(store.total_warning_count(), 0);

    store.clear();
    assert!(store.for_path(path_a).is_empty());
    assert_eq!(store.total_error_count(), 0);
}

#[test]
fn normalize_path_matches_relative_and_canonical_paths() {
    // Existing file: relative vs canonical absolute path.
    let rel_existing = Path::new("src/./lib.rs");
    let abs_existing = std::env::current_dir().unwrap().join("src/lib.rs");
    let canonical_existing = std::fs::canonicalize(&abs_existing).unwrap();

    assert_eq!(normalize_path(rel_existing), canonical_existing);
    assert_eq!(normalize_path(&abs_existing), canonical_existing);

    // Non-existing file: relative with `.` and `..` vs canonical-parent absolute path.
    let rel_missing = Path::new("src/./nonexistent_sub/../does_not_exist_12345.rs");
    let abs_missing = std::env::current_dir()
        .unwrap()
        .join("src/does_not_exist_12345.rs");
    assert_eq!(normalize_path(rel_missing), normalize_path(&abs_missing));

    // Store keys normalize both existing and non-existing paths identically.
    let mut store = DiagnosticStore::new();
    store.replace_for_path(
        rel_existing,
        vec![item(10, 2, 5, DiagnosticSeverity::Error, "relative insert")],
    );
    assert_eq!(store.for_path(&canonical_existing).len(), 1);
    assert_eq!(store.error_count_for_path(&abs_existing), 1);

    store.clear_path(&canonical_existing);
    assert!(store.for_path(rel_existing).is_empty());

    // Verify with a real temp file created and cleaned up.
    let unique = format!(
        "lumen_diag_norm_test_{}_{}.rs",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let temp_file: PathBuf = std::env::temp_dir().join(&unique);
    std::fs::write(&temp_file, "fn main() {}\n").unwrap();
    let canonical_temp = std::fs::canonicalize(&temp_file).unwrap();
    let dotted_temp = std::env::temp_dir().join(".").join(&unique);

    assert_eq!(normalize_path(&dotted_temp), canonical_temp);
    store.replace_for_path(
        &dotted_temp,
        vec![item(0, 0, 2, DiagnosticSeverity::Warning, "temp warn")],
    );
    assert_eq!(store.for_path(&canonical_temp).len(), 1);

    let _ = std::fs::remove_file(&temp_file);
}

#[test]
fn set_cursor_line_col_clamping_empty_utf8_and_crlf() {
    // 1. Empty document clamping.
    let mut empty = Document::new();
    empty.set_cursor_line_col(0, 0);
    assert_eq!(empty.line_col(), (0, 0));
    assert_eq!(empty.cursor_char(), 0);

    empty.set_cursor_line_col(0, 50);
    assert_eq!(empty.line_col(), (0, 0));
    assert_eq!(empty.cursor_char(), 0);

    empty.set_cursor_line_col(usize::MAX, usize::MAX);
    assert_eq!(empty.line_col(), (0, 0));
    assert_eq!(empty.cursor_char(), 0);

    // 2. Multi-byte UTF-8 columns and out-of-bounds clamping.
    let mut utf8_doc = Document::from_text("aé🦀中\nξ✨\n");
    assert_eq!(utf8_doc.len_lines(), 3);

    utf8_doc.set_cursor_line_col(0, 2);
    assert_eq!(utf8_doc.line_col(), (0, 2));
    assert_eq!(utf8_doc.cursor_char(), 2);

    utf8_doc.set_cursor_line_col(0, 999);
    assert_eq!(utf8_doc.line_col(), (0, 4));
    assert_eq!(utf8_doc.cursor_char(), 4);

    utf8_doc.set_cursor_line_col(1, 1);
    assert_eq!(utf8_doc.line_col(), (1, 1));
    assert_eq!(utf8_doc.cursor_char(), 6);

    // Trailing empty line after final '\n'.
    utf8_doc.set_cursor_line_col(99, 99);
    assert_eq!(utf8_doc.line_col(), (2, 0));

    // 3. CRLF and Unicode line separators never split CRLF pairs.
    let mut crlf_doc = Document::from_text("ab\r\ncd\u{2028}ef");
    crlf_doc.set_cursor_line_col(0, 100);
    assert_eq!(crlf_doc.line_col(), (0, 2));
    assert_eq!(crlf_doc.cursor_char(), 2);

    crlf_doc.set_cursor_line_col(1, 1);
    assert_eq!(crlf_doc.line_col(), (1, 1));
    assert_eq!(crlf_doc.cursor_char(), 5);

    crlf_doc.set_cursor_line_col(2, 10);
    assert_eq!(crlf_doc.line_col(), (2, 2));

    // 4. `set_cursor_line_col` resets `preferred_col`.
    let mut nav_doc = Document::from_text("0123456789\n01\n0123456789");
    nav_doc.set_cursor_line_col(0, 8);
    nav_doc.move_down();
    assert_eq!(nav_doc.line_col(), (1, 2));
    // Jump explicitly to (1, 1); preferred_col must be cleared.
    nav_doc.set_cursor_line_col(1, 1);
    nav_doc.move_down();
    assert_eq!(nav_doc.line_col(), (2, 1));
}
