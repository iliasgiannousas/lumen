use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{
    Document, HighlightKind, Language, ParseStats, SyntaxHighlighter, WorkspaceIndex,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("lumen_core_m2_{prefix}_{pid}_{id}"));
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

fn assert_gapless_utf8_spans(
    text: &str,
    expected_range: Range<usize>,
    spans: &[(Range<usize>, HighlightKind)],
) {
    if expected_range.is_empty() {
        assert!(spans.is_empty(), "expected empty spans, got {spans:?}");
        return;
    }
    assert!(
        !spans.is_empty(),
        "expected non-empty spans for range {expected_range:?}"
    );
    assert_eq!(spans[0].0.start, expected_range.start);
    assert_eq!(spans.last().unwrap().0.end, expected_range.end);

    let mut prev_end = expected_range.start;
    for (range, _) in spans {
        assert!(range.start < range.end, "span must be non-empty: {range:?}");
        assert_eq!(
            range.start, prev_end,
            "spans must be sorted, non-overlapping, and gapless: expected {prev_end}, got {}",
            range.start
        );
        assert!(
            text.is_char_boundary(range.start),
            "span start {} is not on UTF-8 boundary in {:?}",
            range.start,
            text
        );
        assert!(
            text.is_char_boundary(range.end),
            "span end {} is not on UTF-8 boundary in {:?}",
            range.end,
            text
        );
        prev_end = range.end;
    }
}

fn assert_line_spans_match_document(
    doc: &Document,
    line_range: Range<usize>,
    per_line: &[Vec<(Range<usize>, HighlightKind)>],
) {
    let expected_count = line_range
        .end
        .min(doc.len_lines())
        .saturating_sub(line_range.start.min(doc.len_lines()));
    assert_eq!(per_line.len(), expected_count);

    for (offset, spans) in per_line.iter().enumerate() {
        let line_idx = line_range.start + offset;
        let line_str = doc.line_str(line_idx).expect("line exists");
        assert_gapless_utf8_spans(&line_str, 0..line_str.len(), spans);
    }
}

fn find_token_kind(
    line: &str,
    spans: &[(Range<usize>, HighlightKind)],
    token: &str,
) -> Option<HighlightKind> {
    spans
        .iter()
        .find(|(r, _)| line.get(r.clone()) == Some(token))
        .map(|(_, kind)| *kind)
}

fn kind_covering_token(
    line: &str,
    spans: &[(Range<usize>, HighlightKind)],
    token: &str,
) -> Option<HighlightKind> {
    let start = line.find(token)?;
    let end = start + token.len();
    spans
        .iter()
        .find(|(r, _)| r.start <= start && r.end >= end)
        .map(|(_, kind)| *kind)
}

#[test]
fn language_from_path_and_display_name_table() {
    let cases: &[(Option<&str>, Language, &str)] = &[
        (Some("main.rs"), Language::Rust, "Rust"),
        (Some("crates/lumen-core/src/lib.rs"), Language::Rust, "Rust"),
        (Some("LIB.RS"), Language::Rust, "Rust"),
        (Some("Mixed.Rs"), Language::Rust, "Rust"),
        (Some("package.json"), Language::Json, "JSON"),
        (Some("dir/SETTINGS.JSON"), Language::Json, "JSON"),
        (Some("Cargo.toml"), Language::Toml, "TOML"),
        (Some("CONFIG.TOML"), Language::Toml, "TOML"),
        (Some("notes.txt"), Language::PlainText, "Plain Text"),
        (Some("README.md"), Language::Markdown, "Markdown"),
        (Some("Makefile"), Language::PlainText, "Plain Text"),
        (Some(".gitignore"), Language::PlainText, "Plain Text"),
        (None, Language::PlainText, "Plain Text"),
    ];

    for &(raw_path, expected_lang, expected_display) in cases {
        let path = raw_path.map(Path::new);
        let detected = Language::from_path(path);
        assert_eq!(detected, expected_lang, "path: {raw_path:?}");
        assert_eq!(detected.display_name(), expected_display);
    }
}

#[test]
fn highlight_kind_palette_and_capture_mapping() {
    let palette_cases = [
        (HighlightKind::Keyword, [0xF5, 0x9E, 0x0B]),  // #F59E0B
        (HighlightKind::String, [0xA3, 0xE6, 0x35]),   // #A3E635
        (HighlightKind::Comment, [0x64, 0x74, 0x8B]),  // #64748B
        (HighlightKind::Function, [0x38, 0xBD, 0xF8]), // #38BDF8
        (HighlightKind::Type, [0xFD, 0xE6, 0x8A]),     // #FDE68A
        (HighlightKind::NumberConstant, [0xFB, 0x92, 0x3C]), // #FB923C
        (HighlightKind::Variable, [0xE2, 0xE8, 0xF0]), // #E2E8F0
        (HighlightKind::Punctuation, [0x94, 0xA3, 0xB8]), // #94A3B8
    ];

    for (kind, expected_rgb) in palette_cases {
        assert_eq!(kind.to_rgb(), expected_rgb, "palette mismatch for {kind:?}");
    }

    let capture_cases = [
        ("keyword", HighlightKind::Keyword),
        ("keyword.control", HighlightKind::Keyword),
        ("keyword.function", HighlightKind::Keyword),
        ("string", HighlightKind::String),
        ("string.special", HighlightKind::String),
        ("string.special.key", HighlightKind::String),
        ("escape", HighlightKind::String),
        ("comment", HighlightKind::Comment),
        ("comment.line", HighlightKind::Comment),
        ("comment.documentation", HighlightKind::Comment),
        ("function", HighlightKind::Function),
        ("function.method", HighlightKind::Function),
        ("function.builtin", HighlightKind::Function),
        ("constructor", HighlightKind::Type),
        ("type", HighlightKind::Type),
        ("type.builtin", HighlightKind::Type),
        ("number", HighlightKind::NumberConstant),
        ("float", HighlightKind::NumberConstant),
        ("constant", HighlightKind::NumberConstant),
        ("constant.builtin", HighlightKind::NumberConstant),
        ("boolean", HighlightKind::NumberConstant),
        ("punctuation", HighlightKind::Punctuation),
        ("punctuation.bracket", HighlightKind::Punctuation),
        ("punctuation.delimiter", HighlightKind::Punctuation),
        ("operator", HighlightKind::Punctuation),
        ("variable", HighlightKind::Variable),
        ("variable.parameter", HighlightKind::Variable),
        ("property", HighlightKind::Variable),
        ("label", HighlightKind::Variable),
        ("something.unrecognized", HighlightKind::Variable),
        ("", HighlightKind::Variable),
    ];

    for (capture, expected_kind) in capture_cases {
        assert_eq!(
            HighlightKind::from_capture_name(capture),
            expected_kind,
            "capture {capture:?}"
        );
    }
}

#[test]
fn syntax_highlighting_rust_json_toml_and_span_invariants() {
    let mut hl = SyntaxHighlighter::new();

    // Rust: keywords, strings, comments, functions, types, numbers/booleans, identifiers, punctuation.
    let rust_src = concat!(
        "// warm amber\n",
        "struct Item { count: i32 }\n",
        "fn compute(val: i32) -> bool {\n",
        "    let msg = \"ok\";\n",
        "    let flag = true;\n",
        "    val == 42 && flag && msg.is_empty()\n",
        "}\n",
    );
    let rust_doc = Document::from_text_with_language(rust_src, Language::Rust);
    let rust_full_spans = hl.highlight_byte_range(&rust_doc, 0..rust_src.len());
    assert_gapless_utf8_spans(rust_src, 0..rust_src.len(), &rust_full_spans);

    let rust_lines = hl.highlight_line_spans(&rust_doc, 0..rust_doc.len_lines());
    assert_line_spans_match_document(&rust_doc, 0..rust_doc.len_lines(), &rust_lines);

    let l0 = rust_doc.line_str(0).unwrap();
    assert_eq!(rust_lines[0], vec![(0..l0.len(), HighlightKind::Comment)]);

    let l1 = rust_doc.line_str(1).unwrap();
    assert_eq!(
        find_token_kind(&l1, &rust_lines[1], "struct"),
        Some(HighlightKind::Keyword)
    );
    assert_eq!(
        find_token_kind(&l1, &rust_lines[1], "Item"),
        Some(HighlightKind::Type)
    );
    assert_eq!(
        find_token_kind(&l1, &rust_lines[1], "i32"),
        Some(HighlightKind::Type)
    );
    assert_eq!(
        find_token_kind(&l1, &rust_lines[1], "{"),
        Some(HighlightKind::Punctuation)
    );

    let l2 = rust_doc.line_str(2).unwrap();
    assert_eq!(
        find_token_kind(&l2, &rust_lines[2], "fn"),
        Some(HighlightKind::Keyword)
    );
    assert_eq!(
        find_token_kind(&l2, &rust_lines[2], "compute"),
        Some(HighlightKind::Function)
    );
    assert_eq!(
        find_token_kind(&l2, &rust_lines[2], "bool"),
        Some(HighlightKind::Type)
    );

    let l3 = rust_doc.line_str(3).unwrap();
    assert_eq!(
        find_token_kind(&l3, &rust_lines[3], "let"),
        Some(HighlightKind::Keyword)
    );
    assert_eq!(
        find_token_kind(&l3, &rust_lines[3], "\"ok\""),
        Some(HighlightKind::String)
    );
    assert_eq!(
        find_token_kind(&l3, &rust_lines[3], ";"),
        Some(HighlightKind::Punctuation)
    );

    let l4 = rust_doc.line_str(4).unwrap();
    assert_eq!(
        find_token_kind(&l4, &rust_lines[4], "true"),
        Some(HighlightKind::NumberConstant)
    );

    let l5 = rust_doc.line_str(5).unwrap();
    assert_eq!(
        kind_covering_token(&l5, &rust_lines[5], "val"),
        Some(HighlightKind::Variable)
    );
    assert_eq!(
        kind_covering_token(&l5, &rust_lines[5], "flag"),
        Some(HighlightKind::Variable)
    );
    assert_eq!(
        find_token_kind(&l5, &rust_lines[5], "42"),
        Some(HighlightKind::NumberConstant)
    );
    assert_eq!(
        find_token_kind(&l5, &rust_lines[5], "is_empty"),
        Some(HighlightKind::Function)
    );

    // JSON: keys, strings, escape sequences, numbers, booleans, null.
    let json_src = "{\"name\": \"lu\\nmen\", \"count\": 7, \"ok\": false, \"extra\": null}\n";
    let json_doc = Document::from_text_with_language(json_src, Language::Json);
    let json_full = hl.highlight_byte_range(&json_doc, 0..json_src.len());
    assert_gapless_utf8_spans(json_src, 0..json_src.len(), &json_full);

    let json_lines = hl.highlight_line_spans(&json_doc, 0..json_doc.len_lines());
    assert_line_spans_match_document(&json_doc, 0..json_doc.len_lines(), &json_lines);
    let jl0 = json_doc.line_str(0).unwrap();
    assert_eq!(
        find_token_kind(&jl0, &json_lines[0], "\"name\""),
        Some(HighlightKind::String)
    );
    assert_eq!(
        find_token_kind(&jl0, &json_lines[0], "\"lu\\nmen\""),
        Some(HighlightKind::String)
    );
    assert_eq!(
        find_token_kind(&jl0, &json_lines[0], "7"),
        Some(HighlightKind::NumberConstant)
    );
    assert_eq!(
        find_token_kind(&jl0, &json_lines[0], "false"),
        Some(HighlightKind::NumberConstant)
    );
    assert_eq!(
        find_token_kind(&jl0, &json_lines[0], "null"),
        Some(HighlightKind::NumberConstant)
    );

    // TOML: comment, table header, keys, string, number, boolean.
    let toml_src = "# manifest\n[package]\nname = \"lumen\"\nedition = 2024\npublish = false\n";
    let toml_doc = Document::from_text_with_language(toml_src, Language::Toml);
    let toml_full = hl.highlight_byte_range(&toml_doc, 0..toml_src.len());
    assert_gapless_utf8_spans(toml_src, 0..toml_src.len(), &toml_full);

    let toml_lines = hl.highlight_line_spans(&toml_doc, 0..toml_doc.len_lines());
    assert_line_spans_match_document(&toml_doc, 0..toml_doc.len_lines(), &toml_lines);
    let tl0 = toml_doc.line_str(0).unwrap();
    assert_eq!(toml_lines[0], vec![(0..tl0.len(), HighlightKind::Comment)]);
    let tl1 = toml_doc.line_str(1).unwrap();
    assert_eq!(
        find_token_kind(&tl1, &toml_lines[1], "package"),
        Some(HighlightKind::Type)
    );
    let tl2 = toml_doc.line_str(2).unwrap();
    assert_eq!(
        find_token_kind(&tl2, &toml_lines[2], "name"),
        Some(HighlightKind::Type)
    );
    assert_eq!(
        find_token_kind(&tl2, &toml_lines[2], "\"lumen\""),
        Some(HighlightKind::String)
    );
    let tl3 = toml_doc.line_str(3).unwrap();
    assert_eq!(
        find_token_kind(&tl3, &toml_lines[3], "2024"),
        Some(HighlightKind::NumberConstant)
    );
    let tl4 = toml_doc.line_str(4).unwrap();
    assert_eq!(
        find_token_kind(&tl4, &toml_lines[4], "false"),
        Some(HighlightKind::NumberConstant)
    );
}

#[test]
fn highlight_edge_cases_empty_crlf_unicode_and_invalid_ranges() {
    let mut hl = SyntaxHighlighter::new();

    // Empty document (Rust and PlainText).
    let empty_rust = Document::from_text_with_language("", Language::Rust);
    assert!(hl.highlight_byte_range(&empty_rust, 0..10).is_empty());
    let empty_lines = hl.highlight_line_spans(&empty_rust, 0..5);
    assert_eq!(empty_lines, vec![Vec::new()]);

    // CRLF and empty lines in Rust.
    let crlf_src = "fn a() {}\r\n\r\nlet x = \"é🦀\";\r\n";
    let crlf_doc = Document::from_text_with_language(crlf_src, Language::Rust);
    let crlf_lines = hl.highlight_line_spans(&crlf_doc, 0..crlf_doc.len_lines());
    assert_line_spans_match_document(&crlf_doc, 0..crlf_doc.len_lines(), &crlf_lines);
    assert!(
        crlf_lines[1].is_empty(),
        "empty CRLF line must yield empty vec"
    );
    assert!(
        crlf_lines[3].is_empty(),
        "trailing empty line must yield empty vec"
    );
    let line2 = crlf_doc.line_str(2).unwrap();
    assert_eq!(
        find_token_kind(&line2, &crlf_lines[2], "\"é🦀\""),
        Some(HighlightKind::String)
    );

    // Non-UTF-8-boundary byte range, inverted range, out-of-bounds range.
    let utf8_src = "let s = \"é🦀\";";
    let utf8_doc = Document::from_text_with_language(utf8_src, Language::Rust);
    let crab_byte = utf8_src.find('🦀').unwrap();
    // Slice right through the middle of 'é' and '🦀'.
    let snapped = hl.highlight_byte_range(&utf8_doc, (crab_byte - 1)..(crab_byte + 2));
    assert!(!snapped.is_empty());
    for (r, _) in &snapped {
        assert!(utf8_src.is_char_boundary(r.start));
        assert!(utf8_src.is_char_boundary(r.end));
    }
    assert!(snapped[0].0.start < crab_byte);
    assert!(snapped.last().unwrap().0.end >= crab_byte + 2);
    assert_gapless_utf8_spans(
        utf8_src,
        snapped[0].0.start..snapped.last().unwrap().0.end,
        &snapped,
    );

    // Inverted / empty / beyond-EOF ranges return empty.
    assert!(hl.highlight_byte_range(&utf8_doc, 5..5).is_empty());
    #[allow(clippy::reversed_empty_ranges)]
    {
        assert!(hl.highlight_byte_range(&utf8_doc, 8..3).is_empty());
        assert!(hl.highlight_line_spans(&utf8_doc, 5..2).is_empty());
    }
    assert!(hl.highlight_byte_range(&utf8_doc, 1000..2000).is_empty());
    assert!(hl.highlight_line_spans(&utf8_doc, 99..120).is_empty());

    // PlainText fallback and set_language / open_file / save_file_as transitions.
    let plain = Document::from_text("fn ignored() {}");
    assert_eq!(plain.language(), Language::PlainText);
    assert!(plain.tree().is_none());
    assert_eq!(plain.parse_stats(), ParseStats::default());
    assert_eq!(
        hl.highlight_byte_range(&plain, 0..plain.text().len()),
        vec![(0..plain.text().len(), HighlightKind::Variable)]
    );

    let dir = TempDirGuard::new("lang_switch");
    let txt_path = dir.path().join("notes.txt");
    let rs_path = dir.path().join("main.rs");
    fs::write(&txt_path, "fn main() { let n = 1; }\n").unwrap();

    let mut opened = Document::open_file(&txt_path).unwrap();
    assert_eq!(opened.language(), Language::PlainText);
    assert!(opened.tree().is_none());

    opened.save_file_as(&rs_path).unwrap();
    assert_eq!(opened.language(), Language::Rust);
    assert!(opened.tree().is_some());
    assert_eq!(opened.parse_stats().full_parses, 1);

    let line0_spans = hl.highlight_line_spans(&opened, 0..1);
    let line0 = opened.line_str(0).unwrap();
    assert_eq!(
        find_token_kind(&line0, &line0_spans[0], "fn"),
        Some(HighlightKind::Keyword)
    );
}

#[test]
fn viewport_scoping_on_large_5000_line_rust_file() {
    let mut src = String::with_capacity(5000 * 52);
    for i in 0..5000 {
        src.push_str(&format!(
            "fn item_{i}(arg: usize) -> usize {{ arg + {i} }} // line {i}\n"
        ));
    }

    let doc = Document::from_text_with_language(&src, Language::Rust);
    assert_eq!(doc.len_lines(), 5001);

    let mut hl = SyntaxHighlighter::new();
    let viewport = 2500..2530;
    let spans = hl.highlight_line_spans(&doc, viewport.clone());
    assert_eq!(spans.len(), 30);
    assert_line_spans_match_document(&doc, viewport.clone(), &spans);

    // Check semantic accuracy inside the narrow viewport slice.
    let line_2510 = doc.line_str(2510).unwrap();
    let row = &spans[10];
    assert_eq!(
        find_token_kind(&line_2510, row, "fn"),
        Some(HighlightKind::Keyword)
    );
    assert_eq!(
        find_token_kind(&line_2510, row, "item_2510"),
        Some(HighlightKind::Function)
    );
    assert_eq!(
        find_token_kind(&line_2510, row, "usize"),
        Some(HighlightKind::Type)
    );
    assert_eq!(
        find_token_kind(&line_2510, row, "2510"),
        Some(HighlightKind::NumberConstant)
    );
    assert_eq!(
        find_token_kind(&line_2510, row, "// line 2510"),
        Some(HighlightKind::Comment)
    );

    // Line-range clamping at EOF.
    let tail = hl.highlight_line_spans(&doc, 4998..5050);
    assert_eq!(tail.len(), 3);
    assert_line_spans_match_document(&doc, 4998..5001, &tail);
    assert!(tail[2].is_empty());
}

#[test]
fn incremental_edits_noop_utf8_crlf_u2028_and_differential_large_file() {
    // Part A: No-ops, UTF-8 (é, 中, 🦀, ZWJ 👨‍👩‍👧‍👦), CRLF (\r\n), and U+2028 edits.
    let initial = "fn greet() {\r\n    let msg = \"hi\";\r\n}\r\n";
    let mut doc = Document::from_text_with_language(initial, Language::Rust);
    assert_eq!(doc.parse_stats().full_parses, 1);
    assert_eq!(doc.parse_stats().incremental_parses, 0);

    // No-op edits must NOT increment incremental_parses.
    doc.set_cursor_line_col(0, 0);
    doc.backspace();
    doc.insert_str("");
    doc.set_cursor_line_col(doc.len_lines() - 1, 999);
    doc.delete();
    assert_eq!(doc.parse_stats().full_parses, 1);
    assert_eq!(doc.parse_stats().incremental_parses, 0);

    // Insert multi-byte UTF-8 + ZWJ emoji inside string literal on line 1.
    let col = doc.line_str(1).unwrap().chars().count() - 2; // before closing `";`
    doc.set_cursor_line_col(1, col);
    doc.insert_str(" é中🦀👨‍👩‍👧‍👦");
    assert_eq!(doc.parse_stats().incremental_parses, 1);

    // Insert CRLF and U+2028 line terminator + comment.
    doc.set_cursor_line_col(0, 0);
    doc.insert_str("// top\r\n// sep\u{2028}let _z = 1;\r\n");
    assert_eq!(doc.parse_stats().incremental_parses, 2);

    // Backspace and delete across multi-byte / CRLF boundaries.
    doc.backspace(); // removes atomic \r\n
    doc.delete(); // removes 'f' of 'fn' or next char
    doc.insert_str("f"); // restore valid fn or modify
    assert_eq!(doc.parse_stats().full_parses, 1);
    assert_eq!(doc.parse_stats().incremental_parses, 5);

    let mut hl = SyntaxHighlighter::new();
    let inc_lines = hl.highlight_line_spans(&doc, 0..doc.len_lines());
    assert_line_spans_match_document(&doc, 0..doc.len_lines(), &inc_lines);

    let fresh_small = Document::from_text_with_language(&doc.text(), Language::Rust);
    assert_eq!(
        doc.tree().unwrap().root_node().to_sexp(),
        fresh_small.tree().unwrap().root_node().to_sexp()
    );
    let fresh_lines = hl.highlight_line_spans(&fresh_small, 0..fresh_small.len_lines());
    assert_eq!(inc_lines, fresh_lines);

    // Part B: Differential check on a 4,000+ line Rust document verifying subtree reuse.
    let mut big_src = String::with_capacity(4200 * 50);
    for i in 0..4200 {
        big_src.push_str(&format!(
            "fn f_{i}(n: i64) -> i64 {{ let v = n + {i}; v }}\n"
        ));
    }
    let mut big_doc = Document::from_text_with_language(&big_src, Language::Rust);
    let total_bytes = big_doc.text().len();
    assert_eq!(big_doc.parse_stats().full_parses, 1);

    // Perform insert_str, backspace, and delete in the middle of the 4,200-line file.
    big_doc.set_cursor_line_col(2100, 0);
    big_doc.insert_str("// café 🦀 👨‍👩‍👧‍👦\r\nfn added(a: i32) -> i32 { a + 99 }\n");
    let after_insert_stats = big_doc.parse_stats();
    assert_eq!(after_insert_stats.full_parses, 1);
    assert_eq!(after_insert_stats.incremental_parses, 1);
    assert!(
        after_insert_stats.last_parse_bytes_read < total_bytes / 10,
        "expected incremental subtree reuse: read {} bytes out of {} total",
        after_insert_stats.last_parse_bytes_read,
        total_bytes
    );

    // Move into `99` and edit via backspace + delete + insert_str.
    big_doc.set_cursor_line_col(2101, 31);
    big_doc.backspace();
    assert_eq!(big_doc.parse_stats().incremental_parses, 2);
    assert!(big_doc.parse_stats().last_parse_bytes_read < total_bytes / 10);

    big_doc.delete();
    assert_eq!(big_doc.parse_stats().incremental_parses, 3);
    assert!(big_doc.parse_stats().last_parse_bytes_read < total_bytes / 10);

    big_doc.insert_str("77");
    let final_stats = big_doc.parse_stats();
    assert_eq!(final_stats.full_parses, 1);
    assert_eq!(final_stats.incremental_parses, 4);
    assert!(
        final_stats.last_parse_bytes_read < total_bytes / 10,
        "expected incremental subtree reuse on final edit: read {} bytes out of {} total",
        final_stats.last_parse_bytes_read,
        total_bytes
    );

    // Compare AST s-expression and highlight spans around the edited region against a fresh parse.
    let fresh_big = Document::from_text_with_language(&big_doc.text(), Language::Rust);
    assert_eq!(
        big_doc.tree().unwrap().root_node().to_sexp(),
        fresh_big.tree().unwrap().root_node().to_sexp()
    );

    let region = 2095..2108;
    let inc_region_spans = hl.highlight_line_spans(&big_doc, region.clone());
    let fresh_region_spans = hl.highlight_line_spans(&fresh_big, region.clone());
    assert_eq!(inc_region_spans, fresh_region_spans);
    assert_line_spans_match_document(&big_doc, region, &inc_region_spans);
}

#[test]
fn workspace_index_gitignore_default_exclusions_and_fuzzy_ranking() {
    // 1. Non-git temp directory with .gitignore (and nested .gitignore).
    let dir_gi = TempDirGuard::new("gitignore");
    let root_gi = dir_gi.path();
    assert!(!root_gi.join(".git").exists());

    fs::write(root_gi.join(".gitignore"), "*.log\ndist/\nsecret.txt\n").unwrap();
    fs::create_dir_all(root_gi.join("src/nested")).unwrap();
    fs::create_dir_all(root_gi.join("dist")).unwrap();
    fs::write(root_gi.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root_gi.join("src/nested/mod.rs"), "").unwrap();
    fs::write(root_gi.join("src/nested/.gitignore"), "*.tmp\n").unwrap();
    fs::write(root_gi.join("src/nested/cache.tmp"), "ignored").unwrap();
    fs::write(root_gi.join("debug.log"), "ignored").unwrap();
    fs::write(root_gi.join("secret.txt"), "ignored").unwrap();
    fs::write(root_gi.join("dist/bundle.js"), "ignored").unwrap();

    let mut idx_gi = WorkspaceIndex::new(root_gi);
    assert_eq!(idx_gi.root(), root_gi);
    assert_eq!(idx_gi.file_count(), 0); // lazy until search or ensure_scanned

    let all_gi = idx_gi.search("", 50);
    let rels_gi: Vec<&str> = all_gi.iter().map(|m| m.relative_path.as_str()).collect();
    assert!(rels_gi.contains(&"src/main.rs"));
    assert!(rels_gi.contains(&"src/nested/mod.rs"));
    assert!(!rels_gi.contains(&"debug.log"));
    assert!(!rels_gi.contains(&"secret.txt"));
    assert!(!rels_gi.contains(&"dist/bundle.js"));
    assert!(!rels_gi.contains(&"src/nested/cache.tmp"));
    assert!(all_gi.iter().all(|m| m.score == 0));

    // Verify deterministic lexicographical ordering on empty/whitespace query.
    let mut sorted_rels = rels_gi.clone();
    sorted_rels.sort();
    assert_eq!(rels_gi, sorted_rels);
    assert_eq!(idx_gi.search("   ", 50), all_gi);

    // Every IndexedFile / SearchMatch path must be normalized and openable.
    for m in &all_gi {
        assert!(!m.relative_path.contains('\\'));
        assert!(m.path.is_file());
    }
    let main_match = all_gi
        .iter()
        .find(|m| m.relative_path == "src/main.rs")
        .unwrap();
    let opened = Document::open_file(&main_match.path).unwrap();
    assert_eq!(opened.language(), Language::Rust);
    assert_eq!(opened.text(), "fn main() {}\n");

    // 2. Directory with NO .gitignore must still automatically skip target/, .git/, node_modules/.
    let dir_no_gi = TempDirGuard::new("no_gitignore");
    let root_no_gi = dir_no_gi.path();
    fs::create_dir_all(root_no_gi.join("src")).unwrap();
    fs::create_dir_all(root_no_gi.join("target/debug")).unwrap();
    fs::create_dir_all(root_no_gi.join(".git/refs")).unwrap();
    fs::create_dir_all(root_no_gi.join("node_modules/dep")).unwrap();
    fs::write(root_no_gi.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    fs::write(root_no_gi.join("src/lib.rs"), "").unwrap();
    fs::write(root_no_gi.join("target/debug/lib.rlib"), "skip").unwrap();
    fs::write(root_no_gi.join(".git/refs/HEAD"), "skip").unwrap();
    fs::write(root_no_gi.join("node_modules/dep/index.js"), "skip").unwrap();

    let idx_no_gi = WorkspaceIndex::scan(root_no_gi);
    let indexed_rels: Vec<&str> = idx_no_gi
        .files()
        .iter()
        .map(|f| f.relative_path.as_str())
        .collect();
    assert_eq!(indexed_rels, vec!["Cargo.toml", "src/lib.rs"]);

    // 3. Fuzzy ranking and limit/rescan behavior.
    let dir_rank = TempDirGuard::new("fuzzy_rank");
    let root_rank = dir_rank.path();
    fs::create_dir_all(root_rank.join("crates/core/src")).unwrap();
    fs::create_dir_all(root_rank.join("docs/archive/notes")).unwrap();
    fs::write(root_rank.join("crates/core/src/syntax.rs"), "").unwrap();
    fs::write(root_rank.join("docs/archive/notes/s_y_n_t_a_x.txt"), "").unwrap();
    fs::write(root_rank.join("crates/core/src/lib.rs"), "").unwrap();
    fs::write(root_rank.join("Cargo.toml"), "").unwrap();

    let mut idx_rank = WorkspaceIndex::scan(root_rank);
    let ranked = idx_rank.search("syntax", 10);
    assert!(ranked.len() >= 2);
    assert_eq!(ranked[0].relative_path, "crates/core/src/syntax.rs");
    assert!(ranked[0].score >= ranked[1].score);

    // Limit parameter is respected.
    let limited = idx_rank.search("", 2);
    assert_eq!(limited.len(), 2);
    assert!(idx_rank.search("syntax", 0).is_empty());

    // Rescan picks up newly created files.
    fs::write(root_rank.join("crates/core/src/syntax_extra.rs"), "").unwrap();
    idx_rank.rescan();
    let after_rescan = idx_rank.search("syntax_extra", 5);
    assert_eq!(
        after_rescan.first().map(|m| m.relative_path.as_str()),
        Some("crates/core/src/syntax_extra.rs")
    );
}

#[test]
fn all_popular_languages_detect_and_highlight() {
    let cases = [
        (
            "main.go",
            Language::Go,
            "package main\nfunc main() { println(\"hi\") }\n",
        ),
        (
            "build.sh",
            Language::Bash,
            "#!/usr/bin/env bash\nset -euo pipefail\necho \"ok\"\n",
        ),
        (
            "main.c",
            Language::C,
            "#include <stdio.h>\nint main(void) { return 0; }\n",
        ),
        (
            "main.cpp",
            Language::Cpp,
            "#include <vector>\nint main() { return 0; }\n",
        ),
        (
            "Main.java",
            Language::Java,
            "class Main { public static void main(String[] args) {} }\n",
        ),
        (
            "Program.cs",
            Language::CSharp,
            "class Program { static void Main() {} }\n",
        ),
        (
            "app.rb",
            Language::Ruby,
            "def greet(name)\n  puts \"hi #{name}\"\nend\n",
        ),
        (
            "index.html",
            Language::Html,
            "<!DOCTYPE html><html><body>hi</body></html>\n",
        ),
        (
            "style.css",
            Language::Css,
            "body { color: #fff; margin: 0; }\n",
        ),
        (
            "config.yaml",
            Language::Yaml,
            "name: lumen\nenabled: true\n",
        ),
        (
            "README.md",
            Language::Markdown,
            "# Title\n\nSome **bold** text.\n",
        ),
    ];

    let mut hl = SyntaxHighlighter::new();
    for (filename, expected_lang, src) in cases {
        let detected = Language::from_path(Some(Path::new(filename)));
        assert_eq!(detected, expected_lang, "detection failed for {filename}");

        let doc = Document::from_text_with_language(src, expected_lang);
        assert!(doc.tree().is_some(), "tree missing for {filename}");

        let spans = hl.highlight_line_spans(&doc, 0..doc.len_lines());
        assert_line_spans_match_document(&doc, 0..doc.len_lines(), &spans);
        assert!(
            spans
                .iter()
                .flatten()
                .any(|(_, k)| *k != HighlightKind::Variable),
            "expected at least one semantic highlight token for {filename}"
        );
    }
}
