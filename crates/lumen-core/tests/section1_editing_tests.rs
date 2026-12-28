use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::editing::{CaseTransform, CommentTokens, find_matching_bracket};
use lumen_core::encoding::{
    FileEncoding, LineEnding, decode_bytes, decode_bytes_as, encode_string, ensure_final_newline,
    trim_trailing_whitespace,
};
use lumen_core::folding::{FoldKind, FoldRange, FoldState, compute_tree_sitter_folds};
use lumen_core::project_search::{
    ProjectSearchOptions, ReplaceDiffLineKind, SearchOptions, apply_project_replace,
    build_replace_preview, run_project_search_with_progress_ex,
};
use lumen_core::search::{InFileSearchOptions, SearchState};
use lumen_core::snippets::{SnippetLibrary, SnippetSession, parse_snippet_tabstops};
use lumen_core::{Document, Language};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_section1_core_{prefix}_{}_{id}",
            std::process::id()
        ));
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
fn word_navigation_and_deletion_multicursor_utf8_and_crlf() {
    let mut doc = Document::from_text("alpha beta_1.gamma\r\n🦀élan delta");
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 5)); // end of "alpha"
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 12)); // end of "beta_1"
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 13)); // after "."
    doc.move_word_right();
    assert_eq!(doc.line_col(), (0, 18)); // end of "gamma"
    doc.move_word_right();
    assert_eq!(doc.line_col(), (1, 0)); // crosses CRLF atomically!
    doc.move_word_right();
    assert_eq!(doc.line_col(), (1, 1)); // after '🦀' (punct)
    doc.move_word_right();
    assert_eq!(doc.line_col(), (1, 5)); // end of "élan"

    // Word left crosses CRLF atomically and extends selection.
    doc.set_cursor_line_col(1, 0);
    doc.move_word_left_with_selection(true);
    assert_eq!(doc.line_col(), (0, 18));
    assert_eq!(doc.selected_text().as_deref(), Some("\r\n"));

    // Multi-cursor delete_word_left & delete_word_right with single atomic undo.
    let mut mc = Document::from_text("one two\nthree four");
    mc.set_cursor_line_col(0, 7);
    mc.add_cursor_at(mc.len_chars());
    mc.delete_word_left();
    assert_eq!(mc.text(), "one \nthree ");
    assert!(mc.undo());
    assert_eq!(mc.text(), "one two\nthree four");

    let mut mc2 = Document::from_text("one two\nthree four");
    mc2.set_cursor_line_col(0, 0);
    mc2.add_cursor_at(8);
    mc2.delete_word_right();
    assert_eq!(mc2.text(), " two\n four");
    assert!(mc2.undo());
    assert_eq!(mc2.text(), "one two\nthree four");
}

#[test]
fn toggle_line_and_block_comments_across_languages_and_embedded_html() {
    assert_eq!(
        Language::Rust.comment_tokens(),
        CommentTokens {
            line: Some("//"),
            block: Some(("/*", "*/"))
        }
    );
    assert_eq!(
        Language::Python.comment_tokens(),
        CommentTokens {
            line: Some("#"),
            block: None
        }
    );
    assert_eq!(
        Language::Html.comment_tokens(),
        CommentTokens {
            line: None,
            block: Some(("<!--", "-->"))
        }
    );
    assert_eq!(
        Language::Json.comment_tokens(),
        CommentTokens {
            line: None,
            block: None
        }
    );

    // Line comment aligns at minimum indent and toggles cleanly.
    let mut rs =
        Document::from_text_with_language("    let a = 1;\n        let b = 2;", Language::Rust);
    rs.select_all();
    assert!(rs.toggle_line_comment());
    assert_eq!(rs.text(), "    // let a = 1;\n    //     let b = 2;");
    assert!(rs.toggle_line_comment());
    assert_eq!(rs.text(), "    let a = 1;\n        let b = 2;");
    assert!(rs.undo());
    assert_eq!(rs.text(), "    // let a = 1;\n    //     let b = 2;");

    // Block comment wrap & unwrap.
    let mut blk = Document::from_text_with_language("let x = 42;", Language::Rust);
    blk.set_cursor_char(4, false);
    blk.set_cursor_char(9, true); // "x = 4"
    assert!(blk.toggle_block_comment());
    assert_eq!(blk.text(), "let /* x = 4 */2;");
    assert!(blk.toggle_block_comment());
    assert_eq!(blk.text(), "let x = 42;");

    // HTML falls back to <!-- --> on toggle_line_comment, and uses // inside <script>.
    let html_src = "<div>hi</div>\n<script>\nconst x = 1;\n</script>";
    let mut html = Document::from_text_with_language(html_src, Language::Html);
    html.set_cursor_line_col(0, 2);
    assert!(html.toggle_line_comment());
    assert!(html.line_str(0).unwrap().starts_with("<!--"));
    html.set_cursor_line_col(2, 2);
    assert!(html.toggle_line_comment());
    assert_eq!(html.line_str(2).as_deref(), Some("// const x = 1;"));
}

#[test]
fn line_manipulation_and_case_transforms() {
    let mut doc = Document::from_text("first\nsecond\nthird");
    doc.set_cursor_line_col(1, 2);
    assert!(doc.move_lines_up());
    assert_eq!(doc.text(), "second\nfirst\nthird");
    assert_eq!(doc.line_col(), (0, 2));

    assert!(doc.move_lines_down());
    assert_eq!(doc.text(), "first\nsecond\nthird");
    assert_eq!(doc.line_col(), (1, 2));

    assert!(doc.duplicate_lines_down());
    assert_eq!(doc.text(), "first\nsecond\nsecond\nthird");
    assert_eq!(doc.line_col(), (2, 2));

    assert!(doc.delete_lines());
    assert_eq!(doc.text(), "first\nsecond\nthird");

    // Delete last line removes preceding newline cleanly.
    doc.set_cursor_line_col(2, 0);
    assert!(doc.delete_lines());
    assert_eq!(doc.text(), "first\nsecond");

    // Join lines.
    let mut join_doc = Document::from_text("hello   \n   world\n!");
    join_doc.set_cursor_line_col(0, 0);
    assert!(join_doc.join_lines());
    assert_eq!(join_doc.text(), "hello world\n!");

    // Sort lines ascending & descending (ignoring trailing empty line after final \n).
    let mut sort_doc = Document::from_text("cherry\napple\nbanana\n");
    assert!(sort_doc.sort_lines(true));
    assert_eq!(sort_doc.text(), "apple\nbanana\ncherry\n");
    assert!(sort_doc.sort_lines(false));
    assert_eq!(sort_doc.text(), "cherry\nbanana\napple\n");

    // Case transformations.
    let mut case_doc = Document::from_text("helloWorld_test");
    case_doc.select_all();
    assert!(case_doc.transform_case(CaseTransform::SnakeCase));
    assert_eq!(case_doc.text(), "hello_world_test");
    assert!(case_doc.transform_case(CaseTransform::CamelCase));
    assert_eq!(case_doc.text(), "helloWorldTest");
    assert!(case_doc.transform_case(CaseTransform::Uppercase));
    assert_eq!(case_doc.text(), "HELLOWORLDTEST");
    assert!(case_doc.transform_case(CaseTransform::Lowercase));
    assert_eq!(case_doc.text(), "helloworldtest");

    let mut title_doc = Document::from_text("the quick brown_fox");
    title_doc.select_all();
    assert!(title_doc.transform_case(CaseTransform::Titlecase));
    assert_eq!(title_doc.text(), "The Quick Brown_Fox");
}

#[test]
fn indentation_smart_newline_and_auto_pairs() {
    let mut doc = Document::from_text("fn main() {}");
    doc.set_cursor_line_col(0, 11); // between { and }
    assert!(doc.smart_newline(4, true, true));
    assert_eq!(doc.text(), "fn main() {\n    \n}");
    assert_eq!(doc.line_col(), (1, 4));
    assert!(doc.undo());
    assert_eq!(doc.text(), "fn main() {}");

    // Indent & dedent multi-line selection.
    let mut idoc = Document::from_text("one\ntwo");
    idoc.select_all();
    assert!(idoc.indent_lines(2, true));
    assert_eq!(idoc.text(), "  one\n  two");
    assert!(idoc.dedent_lines(2));
    assert_eq!(idoc.text(), "one\ntwo");

    // Auto-pair insertion, closing delimiter skip, backspace pair removal, and selection wrapping.
    let mut pdoc = Document::new();
    assert!(pdoc.insert_auto_pair('('));
    assert_eq!(pdoc.text(), "()");
    assert_eq!(pdoc.cursor_char(), 1);
    assert!(pdoc.handle_closing_delimiter(')'));
    assert_eq!(pdoc.cursor_char(), 2);
    pdoc.move_left();
    assert!(pdoc.backspace_auto_pair());
    assert_eq!(pdoc.text(), "");

    let mut wdoc = Document::from_text("hello");
    wdoc.select_all();
    assert!(wdoc.insert_auto_pair('"'));
    assert_eq!(wdoc.text(), "\"hello\"");
    assert_eq!(wdoc.selected_text().as_deref(), Some("hello"));
}

#[test]
fn bracket_matching_ignores_strings_and_comments_via_tree_sitter() {
    let src = "fn f() {\n    let s = \"(\"; // )\n    let x = [1, 2];\n}";
    let mut doc = Document::from_text_with_language(src, Language::Rust);
    let open_brace = src.find('{').unwrap();
    let close_brace = src.rfind('}').unwrap();
    assert_eq!(
        find_matching_bracket(&doc, open_brace),
        Some((open_brace, close_brace))
    );
    assert_eq!(
        find_matching_bracket(&doc, close_brace),
        Some((close_brace, open_brace))
    );

    // '(' inside string literal must not match anything.
    let str_paren = src.find("\"(").unwrap() + 1;
    assert_eq!(find_matching_bracket(&doc, str_paren), None);

    // Jump to matching bracket.
    doc.set_cursor_char(open_brace, false);
    assert!(doc.jump_to_matching_bracket());
    assert_eq!(doc.cursor_char(), close_brace);
}

#[test]
fn code_folding_imports_grouping_state_and_visual_line_map() {
    let src = "\
use std::fs;
use std::io;
use std::path::Path;

fn helper() {
    let a = 1;
    let b = 2;
}

struct Item {
    x: i32,
}";
    let doc = Document::from_text_with_language(src, Language::Rust);
    let folds = compute_tree_sitter_folds(&doc);
    assert!(folds.contains(&FoldRange::new(0, 2, FoldKind::Imports)));
    assert!(
        folds
            .iter()
            .any(|r| r.start_line == 4 && r.end_line == 7 && r.kind == FoldKind::Function)
    );
    assert!(
        folds
            .iter()
            .any(|r| r.start_line == 9 && r.end_line == 11 && r.kind == FoldKind::Type)
    );

    let mut state = FoldState::new();
    state.set_ranges(folds);
    assert!(state.toggle_fold_at(0)); // collapses imports 0..=2 (hides lines 1, 2)
    assert!(state.is_line_hidden(1));
    assert!(state.is_line_hidden(2));
    assert!(!state.is_line_hidden(4));

    let map = state.visual_line_map(doc.len_lines());
    assert_eq!(map.visual_line_count(), doc.len_lines() - 2);
    assert_eq!(map.doc_to_visual(0), Some(0));
    assert_eq!(map.doc_to_visual(1), None);
    assert_eq!(map.doc_to_nearest_visual(2), Some(0));
    assert_eq!(map.visual_to_doc(1), Some(3));
    assert_eq!(map.doc_to_visual(4), Some(2));

    // unfold_containing reveals hidden line.
    assert!(state.unfold_containing(2));
    assert!(!state.is_line_hidden(2));

    state.fold_all();
    assert!(state.is_line_hidden(5));
    state.unfold_all();
    assert!(!state.is_line_hidden(5));
}

#[test]
fn snippets_library_parsing_tabstops_and_session_navigation() {
    let parsed = parse_snippet_tabstops("fn ${1:name}(${2|a,b|}) -> \\$T {\n    $0\n}");
    assert_eq!(parsed.text, "fn name(a) -> $T {\n    \n}");
    assert!(
        parsed
            .tabstops
            .iter()
            .any(|t| t.index == 1 && t.start_char == 3 && t.end_char == 7)
    );
    assert!(
        parsed
            .tabstops
            .iter()
            .any(|t| t.index == 2 && t.start_char == 8 && t.end_char == 9)
    );
    assert!(parsed.tabstops.iter().any(|t| t.index == 0));

    let dir = TempDirGuard::new("snippets");
    let global_path = dir.path.join("global_snippets.json");
    let ws_path = dir.path.join("ws_snippets.json");
    fs::write(
        &global_path,
        r#"{
            "Custom": {
                "prefix": "cust",
                "body": ["let ${1:x} = ${2:0};", "$0"],
                "language": "rust"
            }
        }"#,
    )
    .unwrap();
    fs::write(
        &ws_path,
        r#"[{
            "name": "Workspace Override",
            "prefix": "cust",
            "body": "const ${1:VAL}: i32 = ${2:1};$0",
            "language": "rust"
        }]"#,
    )
    .unwrap();

    let lib = SnippetLibrary::load_from_paths(Some(&global_path), Some(&ws_path));
    assert!(lib.warnings().is_empty());
    let found = lib.find_by_prefix("cust", Language::Rust).unwrap();
    assert_eq!(found.name, "Workspace Override");

    let mut doc = Document::from_text_with_language("    ", Language::Rust);
    doc.set_cursor_line_col(0, 4);
    let mut session = SnippetSession::start(&mut doc, &found.body_text()).unwrap();
    assert!(session.is_active());
    assert_eq!(doc.selected_text().as_deref(), Some("VAL"));

    // Simulate user typing "MAX" over "VAL" (3 chars -> 3 chars, or "MAX_N" 5 chars).
    let (s, e) = doc.selection_range().unwrap();
    doc.insert_str("MAX_N");
    session.update_on_edit(s, e, 5);
    assert!(session.is_active());

    assert!(session.next_tabstop(&mut doc));
    assert_eq!(doc.selected_text().as_deref(), Some("1"));
    assert!(session.prev_tabstop(&mut doc));
    assert_eq!(doc.selected_text().as_deref(), Some("MAX_N"));
    assert!(session.next_tabstop(&mut doc));
    assert!(session.next_tabstop(&mut doc)); // lands on $0
    assert!(!session.is_active());
}

#[test]
fn in_file_search_options_regex_error_and_atomic_replace() {
    let doc = Document::from_text("foo foobar foo_1 FOO");
    let mut search = SearchState::new();
    search.set_options(
        InFileSearchOptions {
            case_sensitive: true,
            use_regex: false,
            whole_word: true,
        },
        doc.rope(),
    );
    search.set_query("foo", doc.rope());
    assert_eq!(search.match_count(), 1);
    assert_eq!(search.matches()[0].char_start, 0);

    // Invalid regex records error without panic.
    search.set_options(
        InFileSearchOptions {
            case_sensitive: false,
            use_regex: true,
            whole_word: false,
        },
        doc.rope(),
    );
    search.set_query("[unclosed", doc.rope());
    assert!(search.regex_error().is_some());
    assert_eq!(search.match_count(), 0);

    // Regex capture group replacement ($1) as single atomic undo.
    let mut rdoc = Document::from_text("item_1 item_2 item_3");
    let mut rsearch = SearchState::new();
    rsearch.set_options(
        InFileSearchOptions {
            case_sensitive: true,
            use_regex: true,
            whole_word: false,
        },
        rdoc.rope(),
    );
    rsearch.set_query(r"item_(\d+)", rdoc.rope());
    assert_eq!(rsearch.match_count(), 3);

    rsearch.replace_match(&mut rdoc, "[$1]");
    assert_eq!(rdoc.text(), "[1] item_2 item_3");
    assert_eq!(rsearch.replace_all(&mut rdoc, "[$1]"), 2);
    assert_eq!(rdoc.text(), "[1] [2] [3]");
    assert!(rdoc.undo()); // undoes replace_all atomically
    assert_eq!(rdoc.text(), "[1] item_2 item_3");
    assert!(rdoc.undo()); // undoes replace_match atomically
    assert_eq!(rdoc.text(), "item_1 item_2 item_3");
}

#[test]
fn project_search_ex_whole_word_replace_preview_and_apply() {
    let dir = TempDirGuard::new("proj_replace");
    let f1 = dir.path.join("a.rs");
    let f2 = dir.path.join("b.rs");
    // UTF-8 BOM on f2 to verify encoding preservation on replace!
    fs::write(&f1, "let foo = 1;\nlet foobar = 2;\n").unwrap();
    let f2_bytes = encode_string("fn foo() {}\n", FileEncoding::Utf8Bom, LineEnding::CrLf);
    fs::write(&f2, &f2_bytes).unwrap();

    let opts = ProjectSearchOptions {
        base: SearchOptions {
            query: "foo".to_string(),
            case_sensitive: true,
            use_regex: false,
            ..SearchOptions::default()
        },
        whole_word: true,
    };

    let report =
        run_project_search_with_progress_ex(&dir.path, &opts, || false, |_, _| {}).unwrap();
    assert_eq!(report.total_matches, 2); // skips "foobar"

    let plan = build_replace_preview(&dir.path, &opts, "baz").unwrap();
    assert_eq!(plan.total_replacements, 2);
    assert_eq!(plan.files.len(), 2);
    let a_plan = plan.files.iter().find(|f| f.path == f1).unwrap();
    assert!(
        a_plan
            .preview_lines
            .iter()
            .any(|l| l.kind == ReplaceDiffLineKind::Delete && l.text == "let foo = 1;")
    );
    assert!(
        a_plan
            .preview_lines
            .iter()
            .any(|l| l.kind == ReplaceDiffLineKind::Insert && l.text == "let baz = 1;")
    );

    // Apply only f2 first, verify BOM & CRLF preserved.
    let res1 = apply_project_replace(&plan, Some(&f2)).unwrap();
    assert_eq!(res1.files_modified, 1);
    let raw_f2 = fs::read(&f2).unwrap();
    assert!(raw_f2.starts_with(&[0xEF, 0xBB, 0xBF]));
    let dec_f2 = decode_bytes(&raw_f2);
    assert_eq!(dec_f2.encoding, FileEncoding::Utf8Bom);
    assert_eq!(dec_f2.line_ending, LineEnding::CrLf);
    assert_eq!(dec_f2.text, "fn baz() {}\r\n");

    // Apply all.
    let res_all = apply_project_replace(&plan, None).unwrap();
    assert_eq!(res_all.files_modified, 2);
    assert_eq!(
        fs::read_to_string(&f1).unwrap(),
        "let baz = 1;\nlet foobar = 2;\n"
    );
}

#[test]
fn encoding_detection_conversion_eol_trim_and_final_newline() {
    // UTF-8 BOM
    let bom_bytes = encode_string("hello\r\nworld", FileEncoding::Utf8Bom, LineEnding::CrLf);
    let dec_bom = decode_bytes(&bom_bytes);
    assert_eq!(dec_bom.encoding, FileEncoding::Utf8Bom);
    assert_eq!(dec_bom.line_ending, LineEnding::CrLf);
    assert_eq!(dec_bom.text, "hello\r\nworld");
    assert!(!dec_bom.lossy);

    // UTF-16 LE & BE
    let le_bytes = encode_string("café 🦀\n", FileEncoding::Utf16Le, LineEnding::Lf);
    let dec_le = decode_bytes(&le_bytes);
    assert_eq!(dec_le.encoding, FileEncoding::Utf16Le);
    assert_eq!(dec_le.text, "café 🦀\n");
    assert!(!dec_le.lossy);

    let be_bytes = encode_string("café 🦀\n", FileEncoding::Utf16Be, LineEnding::Lf);
    let dec_be = decode_bytes(&be_bytes);
    assert_eq!(dec_be.encoding, FileEncoding::Utf16Be);
    assert_eq!(dec_be.text, "café 🦀\n");
    assert!(!dec_be.lossy);

    // Windows-1252 (0x80 = €, 0x93/0x94 = smart quotes, 0xE9 = é)
    let win_bytes = [0x80u8, b' ', 0x93, b'a', 0x94, b' ', 0xE9];
    let dec_win = decode_bytes(&win_bytes);
    assert_eq!(dec_win.encoding, FileEncoding::Windows1252);
    assert_eq!(dec_win.text, "€ “a” é");
    let dec_explicit = decode_bytes_as(&win_bytes, FileEncoding::Windows1252);
    assert_eq!(dec_explicit.text, "€ “a” é");

    // Trim trailing whitespace & ensure final newline (LF and CRLF).
    assert_eq!(trim_trailing_whitespace("a  \t\nb \r\nc  "), "a\nb\r\nc");
    assert_eq!(ensure_final_newline("abc", LineEnding::Lf), "abc\n");
    assert_eq!(ensure_final_newline("abc", LineEnding::CrLf), "abc\r\n");
    assert_eq!(ensure_final_newline("abc\n", LineEnding::Lf), "abc\n");

    // Document open_file_with_encoding, convert_line_ending, save_file_with_options.
    let dir = TempDirGuard::new("encoding_doc");
    let path = dir.path.join("win1252.txt");
    fs::write(&path, [0x80u8, b' ', b' ', b'\n', b'x', b'\t']).unwrap();

    let mut doc = Document::open_file_with_encoding(&path, None).unwrap();
    assert_eq!(doc.encoding(), FileEncoding::Windows1252);
    assert_eq!(doc.line_ending(), LineEnding::Lf);
    doc.convert_line_ending(LineEnding::CrLf);
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    assert_eq!(doc.text(), "€  \r\nx\t");

    doc.set_encoding(FileEncoding::Utf8);
    doc.save_file_with_options(true, true).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "€\r\nx\r\n");
}

#[test]
fn toggle_line_comment_block_fallback_minimal_and_trailing_space_at_eof() {
    for (src, lang, expected) in [
        ("/**/", Language::Css, ""),
        ("/* */", Language::Css, ""),
        ("/* */ ", Language::Css, " "),
        ("<!---->", Language::Html, ""),
        ("<!-- -->", Language::Html, ""),
        ("<!-- --> ", Language::Markdown, " "),
    ] {
        let mut doc = Document::from_text_with_language(src, lang);
        assert!(doc.toggle_line_comment(), "failed to uncomment {src:?}");
        assert_eq!(
            doc.text(),
            expected,
            "unexpected uncomment result for {src:?}"
        );
        assert!(doc.undo(), "failed to undo {src:?}");
        assert_eq!(doc.text(), src, "failed to restore {src:?}");
    }
}

#[test]
fn transform_case_combining_marks_preserve_words_and_accents() {
    let mut title = Document::from_text("e\u{0301}lan cafe\u{0301}");
    title.select_all();
    assert!(title.transform_case(CaseTransform::Titlecase));
    assert_eq!(title.text(), "E\u{0301}lan Cafe\u{0301}");

    let mut snake = Document::from_text("cafe\u{0301}AuLait");
    snake.select_all();
    assert!(snake.transform_case(CaseTransform::SnakeCase));
    assert_eq!(snake.text(), "cafe\u{0301}_au_lait");

    let mut camel = Document::from_text("cafe\u{0301}_au_lait");
    camel.select_all();
    assert!(camel.transform_case(CaseTransform::CamelCase));
    assert_eq!(camel.text(), "cafe\u{0301}AuLait");

    let mut trailing_mark = Document::from_text("Cafe\u{0301}");
    trailing_mark.select_all();
    assert!(trailing_mark.transform_case(CaseTransform::CamelCase));
    assert_eq!(trailing_mark.text(), "cafe\u{0301}");
}

#[test]
fn snippet_session_start_selects_all_mirrored_initial_tabstops() {
    let mut doc = Document::from_text_with_language("", Language::Rust);
    let mut session =
        SnippetSession::start(&mut doc, "let ${1:val} = ${1:val}; ${2:next}$0").unwrap();
    assert!(session.is_active());
    assert_eq!(doc.text(), "let val = val; next");
    assert_eq!(doc.selections().len(), 2);
    assert_eq!(doc.selections()[0].range(), (4, 7));
    assert_eq!(doc.selections()[1].range(), (10, 13));

    assert!(session.next_tabstop(&mut doc));
    assert_eq!(doc.selections().len(), 1);
    assert_eq!(doc.selected_text().as_deref(), Some("next"));
    assert!(session.prev_tabstop(&mut doc));
    assert_eq!(doc.selections().len(), 2);
}
