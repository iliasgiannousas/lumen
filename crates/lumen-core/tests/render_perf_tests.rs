use lumen_core::{Document, HighlightKind, Language, SyntaxHighlighter};

#[test]
fn content_generation_bumps_on_insert_undo_redo_and_language() {
    let mut doc = Document::from_text("");
    let g0 = doc.content_generation();
    assert_eq!(g0, doc.content_generation(), "stable without mutation");

    doc.insert_str("a");
    let g1 = doc.content_generation();
    assert_ne!(g0, g1);

    // Coalesced typing must still bump on every keystroke.
    doc.insert_str("b");
    let g2 = doc.content_generation();
    assert_ne!(g1, g2);
    doc.insert_str("c");
    let g3 = doc.content_generation();
    assert_ne!(g2, g3);

    assert!(doc.undo());
    let g4 = doc.content_generation();
    assert_ne!(g3, g4);
    assert!(doc.redo());
    let g5 = doc.content_generation();
    assert_ne!(g4, g5);

    doc.set_language(Language::Rust);
    let g6 = doc.content_generation();
    assert_ne!(g5, g6);
    // No-op language change does not bump.
    doc.set_language(Language::Rust);
    assert_eq!(g6, doc.content_generation());
}

#[test]
fn content_generation_is_unique_across_documents() {
    let a = Document::from_text("same");
    let b = Document::from_text("same");
    assert_ne!(a.content_generation(), b.content_generation());
}

#[test]
fn append_line_prefix_caps_and_strips_terminator() {
    let doc = Document::from_text("héllo wörld\r\nxy\n");
    let mut out = String::new();
    assert_eq!(doc.append_line_prefix(0, 5, &mut out), 5);
    assert_eq!(out, "héllo");
    out.clear();
    assert_eq!(doc.append_line_prefix(0, 1000, &mut out), 11);
    assert_eq!(out, "héllo wörld");
    out.clear();
    assert_eq!(doc.append_line_prefix(1, 1000, &mut out), 2);
    assert_eq!(out, "xy");
    out.clear();
    assert_eq!(doc.append_line_prefix(99, 10, &mut out), 0);
    assert!(out.is_empty());
}

#[test]
fn capped_highlight_matches_uncapped_for_short_lines() {
    let src = "fn main() {\n    let x = 1; // hi\n}\n";
    let doc = Document::from_text_with_language(src, Language::Rust);
    let mut hl = SyntaxHighlighter::new();
    let full = hl.highlight_line_spans(&doc, 0..doc.len_lines());
    let capped = hl.highlight_line_spans_capped(&doc, 0..doc.len_lines(), 256);
    assert_eq!(full, capped);
}

#[test]
fn capped_highlight_is_bounded_for_ultra_long_line() {
    let long = format!("let s = \"{}\";\nfn f() {{}}\n", "x".repeat(50_000));
    let doc = Document::from_text_with_language(&long, Language::Rust);
    let mut hl = SyntaxHighlighter::new();
    let capped = hl.highlight_line_spans_capped(&doc, 0..2, 256);
    assert_eq!(capped.len(), 2);
    for (r, _) in &capped[0] {
        assert!(r.end <= 256, "span {r:?} exceeds cap");
    }
    assert!(!capped[0].is_empty());
    // Short following line is still fully highlighted.
    let full_second = hl.highlight_line_spans(&doc, 1..2);
    assert_eq!(capped[1], full_second[0]);
    assert!(
        capped[0]
            .iter()
            .any(|(_, k)| matches!(k, HighlightKind::Keyword))
    );
}
