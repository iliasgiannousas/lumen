use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use lumen_core::bookmarks::BookmarkStore;
use lumen_core::editing::{CaseTransform, find_matching_bracket};
use lumen_core::encoding::{
    FileEncoding, LineEnding, decode_bytes, decode_bytes_as, encode_string, ensure_final_newline,
    trim_trailing_whitespace,
};
use lumen_core::folding::{FoldKind, FoldState, compute_tree_sitter_folds};
use lumen_core::pane::{ClosedTabEntry, ClosedTabHistory, PaneTabState};
use lumen_core::project_search::{
    MAX_PREVIEW_CHARS, ProjectSearchOptions, SearchOptions, apply_project_replace,
    build_replace_preview, run_project_search_with_progress_ex,
};
use lumen_core::search::{InFileSearchOptions, SearchState};
use lumen_core::session::{SavedPanePins, SavedViewState};
use lumen_core::snippets::{SnippetLibrary, SnippetSession, parse_snippet_tabstops};
use lumen_core::symbols_fallback::{
    enclosing_breadcrumb, enclosing_symbols_at, extract_tree_sitter_outline,
    extract_tree_sitter_outline_nodes, sticky_scroll_headers, sticky_scroll_headers_with_doc,
};
use lumen_core::{
    BufferManager, Document, Language, PaneState, SavedLayout, SavedPane, Selection, SessionState,
    builtin_commands, default_config_toml, default_keybindings_toml, load_session_from_path,
    normalize_path, save_session_to_path,
};
use ropey::Rope;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_challenger_s1_s3_{prefix}_{}_{id}",
            std::process::id()
        ));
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

fn assert_no_cursor_splits_crlf(doc: &Document) {
    let len = doc.len_chars();
    let rope = doc.rope();
    for sel in doc.selections() {
        for pos in [sel.anchor, sel.head] {
            assert!(pos <= len, "selection pos {pos} > len {len}");
            if pos > 0 && pos < len {
                assert!(
                    !(rope.char(pos - 1) == '\r' && rope.char(pos) == '\n'),
                    "selection pos {pos} splits CRLF in {:?}",
                    doc.text()
                );
            }
        }
    }
}

fn assert_disjoint_sorted_selections(doc: &Document) {
    let sels = doc.selections();
    assert!(!sels.is_empty());
    assert!(doc.primary_index() < sels.len());
    for pair in sels.windows(2) {
        assert!(
            pair[0].max() < pair[1].min(),
            "selections overlap or touch: {:?} and {:?}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn extreme_utf8_cjk_combining_marks_emoji_word_ops_and_line_ops() {
    // CJK, combining mark (e + U+0301), ZWJ family emoji, crab emoji, CRLF.
    let src = "日本語 cafe\u{0301} 🦀👨‍👩‍👧‍👦\r\nαβγ_1 δ";
    let mut doc = Document::from_text(src);

    // Move word right across CJK, space, "cafe", combining mark (punct), space, emoji cluster, CRLF.
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 3)); // end of "日本語"
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 8)); // end of "cafe"
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 9)); // after U+0301
    doc.move_word_right();
    // Emoji cluster has 1 crab + 4 people + 3 ZWJ = 8 chars of Punct class.
    assert_eq!(doc.line_col(), (0, 18));
    assert_no_cursor_splits_crlf(&doc);

    // Next word_right crosses CRLF atomically.
    doc.move_word_right();
    assert_eq!(doc.line_col(), (1, 0));
    assert_no_cursor_splits_crlf(&doc);

    // Move word left crosses CRLF atomically back to end of line 0.
    doc.move_word_left();
    assert_eq!(doc.line_col(), (0, 18));
    assert_no_cursor_splits_crlf(&doc);

    // Line manipulation on CJK + emoji + CRLF preserves exact content & undo atomicity.
    let mut line_doc = Document::from_text("🦀_top\r\n日本語_mid\r\ncafe\u{0301}_bot");
    line_doc.set_cursor_line_col(1, 2);
    assert!(line_doc.move_lines_up());
    assert_eq!(line_doc.text(), "日本語_mid\r\n🦀_top\r\ncafe\u{0301}_bot");
    assert_no_cursor_splits_crlf(&line_doc);
    assert!(line_doc.undo());
    assert_eq!(line_doc.text(), "🦀_top\r\n日本語_mid\r\ncafe\u{0301}_bot");

    // Sort lines on CJK/emoji/ASCII.
    let mut sort_doc = Document::from_text("🦀\r\n日本語\r\nalpha\r\n");
    assert!(sort_doc.sort_lines(true));
    assert_eq!(sort_doc.text(), "alpha\r\n日本語\r\n🦀\r\n");
    assert!(sort_doc.undo());
    assert_eq!(sort_doc.text(), "🦀\r\n日本語\r\nalpha\r\n");

    // Case transformation on combining marks must preserve combining mark instead of dropping or splitting word!
    let mut title_doc = Document::from_text("e\u{0301}lan");
    title_doc.select_all();
    assert!(title_doc.transform_case(CaseTransform::Titlecase));
    assert_eq!(
        title_doc.text(),
        "E\u{0301}lan",
        "combining accent inside word must not trigger word-start capitalization on 'l'"
    );

    let mut snake_doc = Document::from_text("cafe\u{0301}AuLait");
    snake_doc.select_all();
    assert!(snake_doc.transform_case(CaseTransform::SnakeCase));
    assert_eq!(
        snake_doc.text(),
        "cafe\u{0301}_au_lait",
        "combining accent must not be stripped by snake_case"
    );
}

#[test]
fn empty_and_single_line_documents_all_editing_operations() {
    // Empty document edge cases.
    let mut empty = Document::new();
    empty.move_word_left();
    empty.move_word_right();
    empty.delete_word_left();
    empty.delete_word_right();
    assert!(!empty.move_lines_up());
    assert!(!empty.move_lines_down());
    assert!(!empty.delete_lines());
    assert!(!empty.join_lines());
    assert!(!empty.sort_lines(true));
    assert!(!empty.transform_case(CaseTransform::Uppercase));
    assert!(!empty.dedent_lines(4));
    assert_eq!(find_matching_bracket(&empty, 0), None);
    assert!(!empty.jump_to_matching_bracket());
    assert!(!empty.is_dirty());

    // Indenting empty single line inserts indent and undoes cleanly.
    assert!(empty.indent_lines(2, true));
    assert_eq!(empty.text(), "  ");
    assert!(empty.undo());
    assert_eq!(empty.text(), "");

    // Duplicate empty line creates 2 lines and undoes cleanly.
    assert!(empty.duplicate_lines_down());
    assert_eq!(empty.text(), "\n");
    assert!(empty.undo());
    assert_eq!(empty.text(), "");

    // Single-line document without trailing newline.
    let mut single = Document::from_text("fn f() { (1) }");
    assert!(!single.move_lines_up());
    assert!(!single.move_lines_down());
    assert!(!single.join_lines());
    assert!(!single.sort_lines(true));
    assert!(single.delete_lines());
    assert_eq!(single.text(), "");
    assert!(single.undo());
    assert_eq!(single.text(), "fn f() { (1) }");
}

#[test]
fn toggle_line_comment_block_fallback_empty_and_minimal_comments_at_eof() {
    // Empty block comments at EOF in HTML, Markdown, and CSS must uncomment cleanly without panic.
    let mut html_spaced = Document::from_text_with_language("<!-- -->", Language::Html);
    assert!(html_spaced.toggle_line_comment());
    assert_eq!(html_spaced.text(), "");
    assert!(html_spaced.undo());
    assert_eq!(html_spaced.text(), "<!-- -->");

    let mut html_tight = Document::from_text_with_language("<!---->", Language::Html);
    assert!(html_tight.toggle_line_comment());
    assert_eq!(html_tight.text(), "");

    let mut css_spaced = Document::from_text_with_language("/* */", Language::Css);
    assert!(css_spaced.toggle_line_comment());
    assert_eq!(css_spaced.text(), "");

    let mut md_spaced = Document::from_text_with_language("<!-- -->", Language::Markdown);
    assert!(md_spaced.toggle_line_comment());
    assert_eq!(md_spaced.text(), "");
}

#[test]
fn mixed_crlf_lf_line_endings_and_atomicity() {
    // Mixed CRLF and LF.
    let mixed = "first\r\nsecond\nthird\r\n";
    assert_eq!(LineEnding::detect(mixed), LineEnding::CrLf); // 2 CRLF vs 1 LF
    let tie = "a\r\nb\nc";
    assert_eq!(LineEnding::detect(tie), LineEnding::CrLf); // 1 CRLF >= 1 LF
    let lf_wins = "a\r\nb\nc\nd";
    assert_eq!(LineEnding::detect(lf_wins), LineEnding::Lf); // 1 CRLF < 2 LF

    assert_eq!(
        LineEnding::apply_to_str("a\rb\r\nc\n", LineEnding::Lf),
        "a\nb\nc\n"
    );
    assert_eq!(
        LineEnding::apply_to_str("a\rb\r\nc\n", LineEnding::CrLf),
        "a\r\nb\r\nc\r\n"
    );

    assert_eq!(
        trim_trailing_whitespace("a \t\r\nb  \nc\t \r d  "),
        "a\r\nb\nc\r d"
    );
    assert_eq!(ensure_final_newline("", LineEnding::CrLf), "");
    assert_eq!(ensure_final_newline("x\r", LineEnding::CrLf), "x\r");
    assert_eq!(ensure_final_newline("x", LineEnding::CrLf), "x\r\n");

    // Mixed CRLF/LF line operations never split CRLF and undo atomically.
    let mut doc = Document::from_text("one   \r\n   two\nthree\r\nfour");
    doc.set_cursor_line_col(0, 1);
    assert!(doc.join_lines());
    assert_eq!(doc.text(), "one two\nthree\r\nfour");
    assert_no_cursor_splits_crlf(&doc);
    assert!(doc.undo());
    assert_eq!(doc.text(), "one   \r\n   two\nthree\r\nfour");
    assert_no_cursor_splits_crlf(&doc);

    // Delete last line on CRLF file without trailing newline.
    let mut crlf_no_tail = Document::from_text("alpha\r\nbeta");
    crlf_no_tail.set_cursor_line_col(1, 2);
    assert!(crlf_no_tail.delete_lines());
    assert_eq!(crlf_no_tail.text(), "alpha");
    assert_no_cursor_splits_crlf(&crlf_no_tail);
    assert!(crlf_no_tail.undo());
    assert_eq!(crlf_no_tail.text(), "alpha\r\nbeta");
}

#[test]
fn multicursor_overlaps_and_undo_redo_atomicity() {
    // Overlapping delete_word_left ranges merge cleanly and undo in 1 step.
    let mut doc = Document::from_text("hello world");
    doc.set_cursor_char(3, false); // "hel|lo"
    doc.add_cursor_at(5); // "hello|"
    doc.delete_word_left();
    assert_eq!(doc.text(), " world");
    assert_disjoint_sorted_selections(&doc);
    assert!(doc.undo());
    assert_eq!(doc.text(), "hello world");
    assert_eq!(doc.selections().len(), 2);
    assert!(doc.redo());
    assert_eq!(doc.text(), " world");

    // Overlapping block comment carets inside same /* ... */ comment deduplicate cleanly.
    let mut blk = Document::from_text_with_language("/* alpha beta */", Language::Rust);
    blk.set_cursor_char(4, false);
    blk.add_cursor_at(10);
    assert!(blk.toggle_block_comment());
    assert_eq!(blk.text(), "alpha beta");
    assert!(blk.undo());
    assert_eq!(blk.text(), "/* alpha beta */");

    // Multi-cursor auto-pair wrap & backspace_auto_pair & undo atomicity.
    let mut pair_doc = Document::from_text("foo bar");
    pair_doc.set_selections_clamped(&[Selection::new(0, 3), Selection::new(4, 7)], 1);
    assert!(pair_doc.insert_auto_pair('('));
    assert_eq!(pair_doc.text(), "(foo) (bar)");
    assert_eq!(pair_doc.primary_index(), 1);
    assert!(pair_doc.undo());
    assert_eq!(pair_doc.text(), "foo bar");
    assert!(pair_doc.redo());
    assert_eq!(pair_doc.text(), "(foo) (bar)");

    let mut pair_caret = Document::new();
    pair_caret.insert_str("a b");
    pair_caret.set_cursor_char(1, false);
    pair_caret.add_cursor_at(3);
    assert!(pair_caret.insert_auto_pair('['));
    assert_eq!(pair_caret.text(), "a[] b[]");
    assert!(pair_caret.backspace_auto_pair());
    assert_eq!(pair_caret.text(), "a b");
    assert!(pair_caret.undo());
    assert_eq!(pair_caret.text(), "a[] b[]");

    // Multi-cursor smart_newline between matching braces with CRLF.
    let mut sn = Document::from_text("fn a() {}\r\nfn b() {}");
    sn.set_line_ending(LineEnding::CrLf);
    sn.set_cursor_line_col(0, 8);
    sn.add_cursor_at(sn.rope().line_to_char(1) + 8);
    assert!(sn.smart_newline(2, true, true));
    assert_eq!(sn.text(), "fn a() {\r\n  \r\n}\r\nfn b() {\r\n  \r\n}");
    assert_no_cursor_splits_crlf(&sn);
    assert!(sn.undo());
    assert_eq!(sn.text(), "fn a() {}\r\nfn b() {}");

    // Multi-cursor delete_lines on non-adjacent lines.
    let mut dl = Document::from_text("L0\nL1\nL2\nL3");
    dl.set_cursor_line_col(0, 1);
    dl.add_cursor_at(dl.rope().line_to_char(2) + 1);
    assert!(dl.delete_lines());
    assert_eq!(dl.text(), "L1\nL3");
    assert!(dl.undo());
    assert_eq!(dl.text(), "L0\nL1\nL2\nL3");
    assert_eq!(dl.selections().len(), 2);
}

#[test]
fn bracket_matching_utf8_and_template_interpolation() {
    // JS template interpolation brackets match while string-literal brackets do not.
    let js = "const s = `hi ( ${fn_call([1, 2])} )`; // }";
    let doc = Document::from_text_with_language(js, Language::JavaScript);
    let interp_open = js.find("fn_call(").unwrap() + "fn_call".len();
    let interp_close = js.find(")} )").unwrap();
    let interp_open_char = js[..interp_open].chars().count();
    let interp_close_char = js[..interp_close].chars().count();
    assert_eq!(
        find_matching_bracket(&doc, interp_open_char),
        Some((interp_open_char, interp_close_char))
    );

    let str_paren = js[..js.find("`hi (").unwrap() + 4].chars().count();
    assert_eq!(find_matching_bracket(&doc, str_paren), None);

    // Rust with multi-byte emoji before brackets.
    let rs = "fn f() { let s = \"🦀(\"; let v = [1, 2]; }";
    let rs_doc = Document::from_text_with_language(rs, Language::Rust);
    let open_sq = rs[..rs.find('[').unwrap()].chars().count();
    let close_sq = rs[..rs.find(']').unwrap()].chars().count();
    assert_eq!(
        find_matching_bracket(&rs_doc, open_sq),
        Some((open_sq, close_sq))
    );
}

#[test]
fn search_regex_catastrophic_zero_width_and_capture_edge_cases() {
    // Catastrophic regex patterns must run in linear time via grep-regex (no ReDoS hang).
    let long = format!("{}c", "a".repeat(500));
    let long_rope = Rope::from_str(&long);
    let mut s = SearchState::new();
    s.set_options(
        InFileSearchOptions {
            case_sensitive: true,
            use_regex: true,
            whole_word: false,
        },
        &long_rope,
    );
    let start = Instant::now();
    s.set_query("(a+)+b", &long_rope);
    assert_eq!(s.match_count(), 0);
    assert!(s.regex_error().is_none());
    s.set_query("(a|aa)+b", &long_rope);
    assert_eq!(s.match_count(), 0);
    assert!(
        start.elapsed().as_millis() < 500,
        "regex evaluation took too long: {:?}",
        start.elapsed()
    );

    // Zero-width regexes: ^, $, \b, a*
    let mut zw = Document::from_text("foo\n\nbar");
    let mut zs = SearchState::new();
    zs.set_options(
        InFileSearchOptions {
            case_sensitive: true,
            use_regex: true,
            whole_word: false,
        },
        zw.rope(),
    );
    zs.set_query("^", zw.rope());
    assert_eq!(zs.match_count(), 3);
    assert_eq!(zs.replace_all(&mut zw, "> "), 3);
    assert_eq!(zw.text(), "> foo\n> \n> bar");
    assert!(zw.undo());
    assert_eq!(zw.text(), "foo\n\nbar");

    // Zero-width + non-empty alternating match "a*": ensure replace_all never corrupts offsets.
    let mut astar_doc = Document::from_text("aba");
    zs.set_query("a*", astar_doc.rope());
    let expected_matches: Vec<(usize, usize)> = zs
        .matches()
        .iter()
        .map(|m| (m.char_start, m.char_end))
        .collect();
    assert!(!expected_matches.is_empty());
    let replaced_count = zs.replace_all(&mut astar_doc, "[$0]");
    assert_eq!(replaced_count, expected_matches.len());
    assert!(astar_doc.undo());
    assert_eq!(astar_doc.text(), "aba");

    // $1 capture edge cases: $$, $0, $1, ${1}, $99, unmatched optional group, trailing $, $x, multi-byte UTF-8.
    let mut cdoc = Document::from_text("🦀🦀 bar");
    let mut cs = SearchState::new();
    cs.set_options(
        InFileSearchOptions {
            case_sensitive: true,
            use_regex: true,
            whole_word: false,
        },
        cdoc.rope(),
    );
    cs.set_query(r"(🦀+)|(bar)", cdoc.rope());
    assert_eq!(cs.match_count(), 2);
    assert_eq!(
        cs.expand_replacement("🦀🦀", "$$:$0:$1:${1}:$2:$99:$x:${1:$"),
        "$:🦀🦀:🦀🦀:🦀🦀:::$x:${1:$"
    );
    assert_eq!(cs.replace_all(&mut cdoc, "[$1|$2|$$]"), 2);
    assert_eq!(cdoc.text(), "[🦀🦀||$] [|bar|$]");
    assert!(cdoc.undo());
    assert_eq!(cdoc.text(), "🦀🦀 bar");
    assert!(cdoc.redo());
    assert_eq!(cdoc.text(), "[🦀🦀||$] [|bar|$]");
}

#[test]
fn project_search_long_utf8_preview_and_zero_width_replace() {
    let dir = TempDirGuard::new("proj_utf8");
    let f = dir.path().join("long_emoji.txt");
    let long_line = format!("{}TARGET_🦀_MATCH{}\n", "🦀".repeat(100), "日".repeat(100));
    fs::write(&f, &long_line).unwrap();

    let opts = ProjectSearchOptions {
        base: SearchOptions {
            query: "TARGET_🦀_MATCH".to_string(),
            case_sensitive: true,
            use_regex: false,
            ..SearchOptions::default()
        },
        whole_word: false,
    };
    let report =
        run_project_search_with_progress_ex(dir.path(), &opts, || false, |_, _| {}).unwrap();
    assert_eq!(report.total_matches, 1);
    let hit = &report.groups[0].matches[0];
    assert!(hit.byte_line_preview.chars().count() <= MAX_PREVIEW_CHARS);
    assert!(
        hit.byte_line_preview
            .is_char_boundary(hit.preview_match_range.start)
    );
    assert!(
        hit.byte_line_preview
            .is_char_boundary(hit.preview_match_range.end)
    );
    assert_eq!(
        &hit.byte_line_preview[hit.preview_match_range.clone()],
        "TARGET_🦀_MATCH"
    );

    // Zero-width regex ^ prefix insertion with CRLF/LF mixed line endings preserved.
    let f2 = dir.path().join("mixed.txt");
    fs::write(&f2, "one\r\ntwo\n").unwrap();
    let zw_opts = ProjectSearchOptions {
        base: SearchOptions {
            query: "^".to_string(),
            case_sensitive: true,
            use_regex: true,
            ..SearchOptions::default()
        },
        whole_word: false,
    };
    let plan = build_replace_preview(dir.path(), &zw_opts, "// ").unwrap();
    let mixed_plan = plan.files.iter().find(|p| p.path == f2).unwrap();
    assert_eq!(mixed_plan.replaced_text, "// one\r\n// two\n");
    apply_project_replace(&plan, Some(&f2)).unwrap();
    assert_eq!(fs::read_to_string(&f2).unwrap(), "// one\r\n// two\n");
}

#[test]
fn encoding_utf16_invalid_surrogates_odd_bytes_and_bom_edges() {
    // Empty input & BOM-only inputs.
    let empty = decode_bytes(&[]);
    assert_eq!(empty.encoding, FileEncoding::Utf8);
    assert_eq!(empty.text, "");
    assert!(!empty.lossy);

    let utf8_bom_only = decode_bytes(&[0xEF, 0xBB, 0xBF]);
    assert_eq!(utf8_bom_only.encoding, FileEncoding::Utf8Bom);
    assert_eq!(utf8_bom_only.text, "");
    assert!(!utf8_bom_only.lossy);

    let le_bom_only = decode_bytes(&[0xFF, 0xFE]);
    assert_eq!(le_bom_only.encoding, FileEncoding::Utf16Le);
    assert_eq!(le_bom_only.text, "");
    assert!(!le_bom_only.lossy);

    let be_bom_only = decode_bytes(&[0xFE, 0xFF]);
    assert_eq!(be_bom_only.encoding, FileEncoding::Utf16Be);
    assert_eq!(be_bom_only.text, "");
    assert!(!be_bom_only.lossy);

    // UTF-16 LE: unpaired high surrogate (0xD800), unpaired low surrogate (0xDC00),
    // reversed pair (0xDC00, 0xD800), valid 'A' (0x0041), plus trailing orphan byte (0x42).
    let mut le_bad = vec![0xFF, 0xFE];
    for unit in [0xD800u16, 0x0041, 0xDC00, 0xDC00, 0xD800, 0x0041] {
        le_bad.extend_from_slice(&unit.to_le_bytes());
    }
    le_bad.push(0x42); // odd trailing byte
    let dec_le = decode_bytes(&le_bad);
    assert_eq!(dec_le.encoding, FileEncoding::Utf16Le);
    assert!(dec_le.lossy);
    assert_eq!(dec_le.text, "\u{FFFD}A\u{FFFD}\u{FFFD}\u{FFFD}A\u{FFFD}");

    // UTF-16 BE: same invalid surrogate patterns + valid surrogate pair for 🦀 (0xD83E, 0xDD80) + odd byte.
    let mut be_bad = vec![0xFE, 0xFF];
    for unit in [0xD800u16, 0xD83E, 0xDD80, 0xDC00] {
        be_bad.extend_from_slice(&unit.to_be_bytes());
    }
    be_bad.push(0x99);
    let dec_be = decode_bytes(&be_bad);
    assert_eq!(dec_be.encoding, FileEncoding::Utf16Be);
    assert!(dec_be.lossy);
    assert_eq!(dec_be.text, "\u{FFFD}🦀\u{FFFD}\u{FFFD}");

    // decode_bytes_as UTF-16 without BOM.
    let raw_le_no_bom: Vec<u8> = [0x0041u16, 0xD800u16]
        .iter()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let dec_as_le = decode_bytes_as(&raw_le_no_bom, FileEncoding::Utf16Le);
    assert_eq!(dec_as_le.encoding, FileEncoding::Utf16Le);
    assert!(dec_as_le.lossy);
    assert_eq!(dec_as_le.text, "A\u{FFFD}");

    // Windows-1252 undefined byte 0x81 marks lossy = true while 0x80 (€) is lossless.
    let win_ok = decode_bytes(&[0x80, 0xE9]);
    assert_eq!(win_ok.encoding, FileEncoding::Windows1252);
    assert!(!win_ok.lossy);
    assert_eq!(win_ok.text, "€é");

    let win_lossy = decode_bytes(&[0x81, 0x8D, 0x8F, 0x90, 0x9D]);
    assert_eq!(win_lossy.encoding, FileEncoding::Windows1252);
    assert!(win_lossy.lossy);
    assert_eq!(win_lossy.text, "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}");

    // UTF-8 BOM + invalid UTF-8 payload.
    let bad_utf8_bom = decode_bytes(&[0xEF, 0xBB, 0xBF, b'a', 0xFF, b'b']);
    assert_eq!(bad_utf8_bom.encoding, FileEncoding::Utf8Bom);
    assert!(bad_utf8_bom.lossy);
    assert_eq!(bad_utf8_bom.text, "a\u{FFFD}b");

    // Round-trip CRLF encode_string -> decode_bytes across all 4 Unicode encodings.
    for enc in [
        FileEncoding::Utf8,
        FileEncoding::Utf8Bom,
        FileEncoding::Utf16Le,
        FileEncoding::Utf16Be,
    ] {
        let encoded = encode_string("α\n🦀\r\n", enc, LineEnding::CrLf);
        let decoded = decode_bytes(&encoded);
        assert_eq!(decoded.encoding, enc);
        assert_eq!(decoded.line_ending, LineEnding::CrLf);
        assert_eq!(decoded.text, "α\r\n🦀\r\n");
        assert!(!decoded.lossy);
    }
}

#[test]
fn snippets_nested_choices_utf8_mirrored_and_undo_atomicity() {
    // Nested placeholder + choice with multi-byte UTF-8 + escaped delimiters + unclosed placeholder.
    let parsed = parse_snippet_tabstops("${1:outer ${2|α,🦀|} \\} \\$}\\n$0");
    assert_eq!(parsed.text, "outer α } $\\n");
    assert!(
        parsed
            .tabstops
            .iter()
            .any(|t| t.index == 2 && t.start_char == 6 && t.end_char == 7)
    );
    assert!(
        parsed
            .tabstops
            .iter()
            .any(|t| t.index == 1 && t.start_char == 0 && t.end_char == 11)
    );

    let unclosed = parse_snippet_tabstops("${1:abc");
    assert_eq!(unclosed.text, "abc");
    assert_eq!(unclosed.tabstops.len(), 1);
    assert_eq!(unclosed.tabstops[0].start_char, 0);
    assert_eq!(unclosed.tabstops[0].end_char, 3);

    // Snippet containing only $0 starts inactive at $0.
    let mut only_zero_doc = Document::from_text("log();");
    only_zero_doc.set_cursor_char(4, false);
    let zero_sess = SnippetSession::start(&mut only_zero_doc, "($0)").unwrap();
    assert!(!zero_sess.is_active());
    assert_eq!(only_zero_doc.text(), "log(());");
    assert_eq!(only_zero_doc.cursor_char(), 5);

    // Snippet replacing a selection undoes in 1 atomic transaction.
    let mut doc = Document::from_text_with_language("    replace_me", Language::Rust);
    doc.set_selections_clamped(&[Selection::new(4, 14)], 0);
    doc.set_line_ending(LineEnding::CrLf);
    let mut sess =
        SnippetSession::start(&mut doc, "fn ${1:f}($2) {\n    $0\n}").expect("active session");
    assert!(sess.is_active());
    assert_eq!(doc.text(), "    fn f() {\r\n        \r\n    }");
    assert_eq!(doc.selected_text().as_deref(), Some("f"));

    // Delete tabstop 1 down to empty, then insert inside empty active tabstop 1.
    let (s, e) = doc.selection_range().unwrap();
    doc.backspace();
    sess.update_on_edit(s, e, 0);
    assert_eq!(sess.current_range(), Some((7, 7)));
    let ins_pos = doc.cursor_char();
    doc.insert_str("go");
    sess.update_on_edit(ins_pos, ins_pos, 2);
    assert_eq!(sess.current_range(), Some((7, 9)));

    // Tab to $2 (empty tabstop between '(' and ')'), then prev back to $1 ("go").
    assert!(sess.next_tabstop(&mut doc));
    assert_eq!(sess.current_index(), Some(2));
    assert!(sess.prev_tabstop(&mut doc));
    assert_eq!(doc.selected_text().as_deref(), Some("go"));

    // Edit outside snippet bounds cancels session cleanly.
    sess.update_on_edit(0, 0, 1);
    assert!(!sess.is_active());

    // Undo restores "go", then empty, then original "    replace_me".
    assert!(doc.undo()); // undoes "go"
    assert!(doc.undo()); // undoes backspace of "f"
    assert!(doc.undo()); // undoes snippet insertion + replacement atomically
    assert_eq!(doc.text(), "    replace_me");

    // Snippet library: invalid JSON produces warning without panic; workspace overrides global.
    let dir = TempDirGuard::new("snip_bad");
    let bad = dir.path().join("bad.json");
    fs::write(&bad, "{not json").unwrap();
    let lib = SnippetLibrary::load_from_paths(Some(&bad), None);
    assert_eq!(lib.warnings().len(), 1);
    assert!(lib.find_by_prefix("fn", Language::Rust).is_some());
}

#[test]
fn nested_folds_unfold_and_visual_line_map_with_edit_shifts() {
    let src = "\
use std::io;
use std::fs;

mod outer {
    fn inner() {
        for i in 0..3 {
            println!(\"{i}\");
        }
    }
}
";
    let mut doc = Document::from_text_with_language(src, Language::Rust);
    let ranges = compute_tree_sitter_folds(&doc);
    let mut fs_state = FoldState::new();
    fs_state.set_ranges(ranges);

    // Outer mod at line 3, inner fn at line 4, for loop at line 5.
    assert!(fs_state.fold(3));
    assert!(fs_state.fold(5));
    assert!(fs_state.is_line_hidden(4));
    assert!(fs_state.is_line_hidden(6));

    // VisualLineMap with outer collapsed hides lines 4..=9.
    let map_outer = fs_state.visual_line_map(doc.len_lines());
    assert_eq!(map_outer.doc_to_visual(3), Some(3));
    assert_eq!(map_outer.doc_to_visual(6), None);
    assert_eq!(map_outer.doc_to_nearest_visual(6), Some(3));

    // Unfold outer (line 3): inner fold at line 5 MUST stay collapsed!
    assert!(fs_state.unfold(3));
    assert!(!fs_state.is_line_hidden(4));
    assert!(fs_state.is_line_hidden(6));
    let map_inner = fs_state.visual_line_map(doc.len_lines());
    assert_eq!(map_inner.doc_to_visual(5), Some(5));
    assert_eq!(map_inner.doc_to_visual(6), None);
    assert_eq!(map_inner.doc_to_visual(7), None); // `for` spans lines 5..=7
    assert_eq!(map_inner.doc_to_visual(8), Some(6)); // line 8 (`}`) follows collapsed 6..=7

    // Probe edit line-shift behavior on FoldState:
    // Insert 2 lines at the top of the file above the folded `for` loop (was at line 5, shifts to line 7).
    fs_state.unfold_all();
    assert!(fs_state.fold(4)); // fold `fn inner()` at line 4
    doc.set_cursor_line_col(0, 0);
    doc.insert_str("// header 1\n// header 2\n");
    let shifted_ranges = compute_tree_sitter_folds(&doc);
    assert!(
        shifted_ranges
            .iter()
            .any(|r| r.start_line == 6 && r.kind == FoldKind::Function)
    );
    fs_state.set_ranges(shifted_ranges);
    // If FoldState lacks shift tracking, line 4 is dropped (or worse, if another fold shifted onto line 4, that wrong fold gets collapsed!).
    assert!(
        !fs_state.is_collapsed(4),
        "stale fold index 4 should not remain collapsed"
    );

    // Check empty/1-line doc produces 0 folds.
    let single = Document::from_text_with_language("fn f() {}", Language::Rust);
    assert!(compute_tree_sitter_folds(&single).is_empty());

    // Check VisualLineMap with 0 total lines never panics.
    let empty_map = FoldState::new().visual_line_map(0);
    assert_eq!(empty_map.total_doc_lines(), 1);
    assert_eq!(empty_map.visual_line_count(), 1);
}

#[test]
fn pinned_tab_invariants_close_others_preview_and_reopen_history() {
    let mut bm = BufferManager::from_document(Document::from_text("p1"));
    let p1 = bm.buffer_ids()[0];
    let p2 = bm.new_document(Document::from_text("p2"));
    let u1 = bm.new_document(Document::from_text("u1"));
    let u2 = bm.new_document(Document::from_text("u2"));
    let prev = bm.new_document(Document::from_text("preview"));

    let mut pane = PaneState::new(0, p1);
    let mut ts = PaneTabState::new();
    pane.open_permanent_tab(p2, &mut ts);
    pane.open_permanent_tab(u1, &mut ts);
    pane.open_permanent_tab(u2, &mut ts);

    // Pin p1 (index 0) and p2 (index 1).
    assert!(pane.pin_tab(0, &mut ts));
    assert!(pane.pin_tab(1, &mut ts));
    assert_eq!(pane.tabs, vec![p1, p2, u1, u2]);

    // Cannot unpin via move_tab_with_state or move across pin boundary.
    assert!(pane.move_tab_with_state(0, 3, &mut ts)); // clamps to index 1
    assert_eq!(pane.tabs, vec![p2, p1, u1, u2]);
    assert!(ts.is_pinned(p1) && ts.is_pinned(p2));

    assert!(pane.move_tab_with_state(3, 0, &mut ts)); // clamps to index 2
    assert_eq!(pane.tabs, vec![p2, p1, u2, u1]);
    assert!(!ts.is_pinned(u2) && !ts.is_pinned(u1));

    // Single-pinned-tab boundary: moving across boundary returns false without corrupting order.
    let mut one_pin_pane = PaneState::new(0, p1);
    let mut one_ts = PaneTabState::new();
    one_pin_pane.open_permanent_tab(u1, &mut one_ts);
    assert!(one_pin_pane.pin_tab(0, &mut one_ts));
    assert!(!one_pin_pane.move_tab_with_state(0, 1, &mut one_ts));
    assert!(!one_pin_pane.move_tab_with_state(1, 0, &mut one_ts));
    assert_eq!(one_pin_pane.tabs, vec![p1, u1]);

    // Preview tab: opening preview on already-pinned tab focuses without unpinning or turning preview.
    assert_eq!(pane.open_preview_tab(p2, &mut ts), None);
    assert_eq!(pane.active_buffer_id(), p2);
    assert!(ts.is_pinned(p2));
    assert!(!ts.is_preview(p2));

    // Open preview tab `prev`, then pin it -> automatically promotes out of preview.
    assert_eq!(pane.open_preview_tab(prev, &mut ts), None);
    assert!(ts.is_preview(prev));
    let prev_idx = pane.tabs.iter().position(|&id| id == prev).unwrap();
    assert!(pane.pin_tab(prev_idx, &mut ts));
    assert!(ts.is_pinned(prev));
    assert!(!ts.is_preview(prev));
    assert_eq!(pane.tabs, vec![p2, p1, prev, u2, u1]);

    // close_other_tabs_respecting_pins on unpinned u2 keeps all pinned tabs + u2,
    // and preserves active_tab if active was pinned.
    pane.switch_to(0); // active is pinned p2
    let u2_idx = pane.tabs.iter().position(|&id| id == u2).unwrap();
    let closed = pane.close_other_tabs_respecting_pins(u2_idx, &mut ts);
    assert_eq!(closed, vec![u1]);
    assert_eq!(pane.tabs, vec![p2, p1, prev, u2]);
    assert_eq!(pane.active_buffer_id(), p2);

    // close_tabs_to_right_respecting_pins from pinned p2 (index 0) closes unpinned u2 only!
    let closed_r = pane.close_tabs_to_right_respecting_pins(0, &mut ts);
    assert_eq!(closed_r, vec![u2]);
    assert_eq!(pane.tabs, vec![p2, p1, prev]);

    // Out-of-bounds pin/unpin/toggle_pin safety.
    assert!(!pane.pin_tab(99, &mut ts));
    assert!(!pane.unpin_tab(99, &mut ts));
    assert_eq!(pane.toggle_pin_tab(99, &mut ts), None);
    assert!(!pane.unpin_tab(0, &mut PaneTabState::new()));

    // ClosedTabHistory capacity 1 & state preservation.
    let mut hist = ClosedTabHistory::with_capacity(0); // clamped to 1
    hist.push(ClosedTabEntry {
        path: Some(PathBuf::from("/tmp/first.rs")),
        title: "first.rs".to_string(),
        pane_id: 0,
        tab_index: 0,
        was_pinned: true,
        scroll_y: 42.5,
        cursor: 10,
    });
    hist.push(ClosedTabEntry {
        path: Some(PathBuf::from("/tmp/second.rs")),
        title: "second.rs".to_string(),
        pane_id: 1,
        tab_index: 2,
        was_pinned: true,
        scroll_y: 120.0,
        cursor: 55,
    });
    assert_eq!(hist.len(), 1);
    let popped = hist.pop().unwrap();
    assert_eq!(popped.title, "second.rs");
    assert!(popped.was_pinned);
    assert_eq!(popped.scroll_y, 120.0);
    assert_eq!(popped.cursor, 55);
}

#[test]
fn bookmark_line_shifts_clamping_renames_and_edge_cycling() {
    let mut store = BookmarkStore::new();
    let a = PathBuf::from("/tmp/ws/a.rs");
    let b = PathBuf::from("/tmp/ws/b.rs");
    let c = PathBuf::from("/tmp/ws/c.rs");

    store.set_for_file(&a, vec![2, 5, 6, 8, 12, 5]);
    assert_eq!(store.bookmarks_for(&a), &[2, 5, 6, 8, 12]);

    // Replace lines 5..9 (4 lines) with 1 line:
    // line 2 unchanged, line 5 stays 5, lines 6 & 8 clamp to 5 (dedup!), line 12 shifts to 9.
    store.shift_on_edit(&a, 5, 4, 1);
    assert_eq!(store.bookmarks_for(&a), &[2, 5, 9]);

    // Delete lines 5..8 (3 lines) completely (new_line_span = 0):
    // line 5 clamps to 5, line 9 shifts to 6.
    store.shift_on_edit(&a, 5, 3, 0);
    assert_eq!(store.bookmarks_for(&a), &[2, 5, 6]);

    // Insert 4 lines at line 5: lines 5 and 6 shift to 9 and 10.
    store.shift_on_edit(&a, 5, 0, 4);
    assert_eq!(store.bookmarks_for(&a), &[2, 9, 10]);

    // Rename merges bookmarks if destination already had entries.
    store.add(&b, 1);
    store.add(&b, 9);
    store.rename_path(&a, &b);
    assert!(store.bookmarks_for(&a).is_empty());
    assert_eq!(store.bookmarks_for(&b), &[1, 2, 9, 10]);

    // Cycling from non-bookmarked file and None path.
    store.add(&c, 4);
    let b_norm = normalize_path(&b);
    let c_norm = normalize_path(&c);
    assert_eq!(store.next_bookmark(None, 0), Some((b_norm.clone(), 1)));
    assert_eq!(store.prev_bookmark(None, 0), Some((c_norm.clone(), 4)));
    assert_eq!(
        store.next_bookmark(Some(Path::new("/tmp/ws/ba.rs")), 0),
        Some((c_norm, 4))
    );
    assert_eq!(
        store.prev_bookmark(Some(Path::new("/tmp/ws/ba.rs")), 0),
        Some((b_norm, 10))
    );

    // clamp_to_line_count(_, 0) clears bookmarks for file.
    store.clamp_to_line_count(&b, 0);
    assert!(store.bookmarks_for(&b).is_empty());
    assert_eq!(store.file_count(), 1);
}

#[test]
fn tree_sitter_outline_malformed_partial_syntax_and_utf16_columns() {
    // Malformed / partial Rust syntax (unclosed paren & incomplete statements) never panics,
    // and surviving symbols after incomplete expressions are still extracted.
    let unclosed_rs = Document::from_text_with_language(
        "fn broken_header(x:\nstruct PartialStruct {\n    field: i32,\n",
        Language::Rust,
    );
    let _ = extract_tree_sitter_outline(&unclosed_rs);

    let partial_rs = "\
fn broken_body() {
    let x = ;
}
/* 🦀 */ fn 日本語_valid() {
    let x = 1;
}
";
    let rs_doc = Document::from_text_with_language(partial_rs, Language::Rust);
    let rs_syms = extract_tree_sitter_outline(&rs_doc);
    assert!(
        rs_syms.iter().any(|s| s.name == "日本語_valid"),
        "expected surviving CJK symbol after malformed body, got: {rs_syms:?}"
    );
    let valid_sym = rs_syms.iter().find(|s| s.name == "日本語_valid").unwrap();
    // "/* " (3) + "🦀" (2 UTF-16 units) + " */ " (4) = 9 UTF-16 units.
    assert_eq!(valid_sym.utf16_col, 9);
    // Line 4 (`let x = 1;`) is enclosed by `日本語_valid`.
    let chain = enclosing_symbols_at(&rs_syms, 4, 4);
    assert_eq!(chain.len(), 1);
    assert_eq!(chain[0].name, "日本語_valid");
    assert_eq!(
        enclosing_breadcrumb(&rs_syms, 4, 4),
        Some("日本語_valid".to_string())
    );
    let sticky = sticky_scroll_headers_with_doc(&rs_doc, &rs_syms, 4, 5);
    assert_eq!(sticky.len(), 1);
    assert_eq!(sticky[0].line, valid_sym.line);

    // UTF-16 column check with 4-byte emoji in string literal before inline function.
    let ts_src = "const x = \"🦀\"; function after_crab() {\n  return 1;\n}\n";
    let ts_doc = Document::from_text_with_language(ts_src, Language::TypeScript);
    let ts_syms = extract_tree_sitter_outline(&ts_doc);
    let after = ts_syms.iter().find(|s| s.name == "after_crab").unwrap();
    // "const x = \"" (11) + "🦀" (2 UTF-16 units) + "\"; " (3) = 16 UTF-16 units.
    assert_eq!(after.utf16_col, 16);
    assert!(
        enclosing_symbols_at(&ts_syms, 0, 16)
            .iter()
            .any(|s| s.name == "after_crab")
    );
    assert!(enclosing_symbols_at(&ts_syms, 0, 15).is_empty());

    // Malformed Python, TypeScript, Go, C++, JSON, TOML never panic.
    for (src, lang) in [
        (
            "class Broken:\n    def ok(self):\n        return\n    def incomplete(",
            Language::Python,
        ),
        ("class Foo { bar() { ", Language::TypeScript),
        ("package p\nfunc broken( {\nfunc ok() {}", Language::Go),
        ("namespace N { void f(", Language::Cpp),
        ("{\"a\": 1, \"b\": ", Language::Json),
        ("[section\nkey = ", Language::Toml),
    ] {
        let d = Document::from_text_with_language(src, lang);
        let _ = extract_tree_sitter_outline_nodes(&d);
        let flat = extract_tree_sitter_outline(&d);
        let _ = sticky_scroll_headers(&flat, 1, 5);
    }

    // Deep nesting exceeding MAX_OUTLINE_DEPTH (48) terminates safely without stack overflow.
    let mut deep_rs = String::new();
    for i in 0..70 {
        deep_rs.push_str(&format!("mod m{i} {{\n"));
    }
    deep_rs.push_str("fn leaf() {}\n");
    for _ in 0..70 {
        deep_rs.push_str("}\n");
    }
    let deep_doc = Document::from_text_with_language(&deep_rs, Language::Rust);
    let deep_syms = extract_tree_sitter_outline(&deep_doc);
    assert!(!deep_syms.is_empty());
    assert!(deep_syms.iter().all(|s| s.depth < 48));
}

#[test]
fn session_pins_bookmarks_and_view_clamping_roundtrip() {
    let dir = TempDirGuard::new("session_edge");
    let path = dir.path().join("session.json");
    let doc = Document::from_text("a\r\nb");
    let view = SavedViewState {
        path: dir.path().join("f.rs"),
        line: 50,
        col: 99,
        scroll_y: f32::INFINITY,
    };
    let clamped = view.clamped_to_document(&doc);
    assert_eq!(clamped.line, 1);
    assert_eq!(clamped.col, 1);
    assert_eq!(clamped.scroll_y, 0.0);

    let mut bm_store = BookmarkStore::new();
    let fa = dir.path().join("a.rs");
    bm_store.add(&fa, 0);
    bm_store.add(&fa, 10);

    let state = SessionState::new(
        dir.path().to_path_buf(),
        SavedLayout::Single(SavedPane {
            tabs: vec![fa.clone()],
            active_tab: 0,
            views: vec![clamped],
        }),
        true,
        None,
    )
    .with_pinned_tabs(vec![SavedPanePins {
        pane_id: 0,
        tabs: vec![fa.clone()],
    }])
    .with_bookmarks(&bm_store);

    save_session_to_path(&state, &path).unwrap();
    let loaded = load_session_from_path(&path).unwrap().unwrap();
    assert_eq!(loaded.pinned_tabs_for_pane(0), std::slice::from_ref(&fa));
    assert_eq!(loaded.pinned_tabs_for_pane(99), &[] as &[PathBuf]);
    assert_eq!(loaded.to_bookmark_store().bookmarks_for(&fa), &[0, 10]);
}

#[test]
fn zero_minimap_hard_exclusion_core_surface() {
    for cmd in builtin_commands() {
        let id = cmd.id.as_str().to_ascii_lowercase();
        let label = cmd.label.to_ascii_lowercase();
        assert!(
            !id.contains("minimap"),
            "unexpected minimap command id: {id}"
        );
        assert!(
            !label.contains("minimap"),
            "unexpected minimap command label: {label}"
        );
    }
    assert!(
        !default_config_toml()
            .to_ascii_lowercase()
            .contains("minimap")
    );
    assert!(
        !default_keybindings_toml()
            .to_ascii_lowercase()
            .contains("minimap")
    );
}
