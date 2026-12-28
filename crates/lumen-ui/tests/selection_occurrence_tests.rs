use lumen_core::{Document, Selection};
use lumen_ui::{OccurrenceHighlight, compute_selection_occurrence_highlights};

#[test]
fn highlights_whole_word_occurrences_and_skips_active_selection() {
    let doc = Document::from_text("let foo = 1;\nfoo();\nlet foobar = 2;\nlet x = foo;\n");
    // Select first "foo" (chars 4..7)
    let selections = [Selection::new(4, 7)];
    let hits = compute_selection_occurrence_highlights(&doc, &selections, 0, 0..4);
    assert_eq!(
        hits,
        vec![
            OccurrenceHighlight {
                line: 1,
                col_start: 0,
                col_end: 3,
            },
            OccurrenceHighlight {
                line: 3,
                col_start: 8,
                col_end: 11,
            },
        ]
    );
}

#[test]
fn highlights_substring_when_selection_is_not_whole_word() {
    let doc = Document::from_text("let foobar = 1;\nlet foo = 2;\nlet barfoo = 3;\n");
    // Select "foo" inside "foobar" (chars 4..7)
    let selections = [Selection::new(4, 7)];
    let hits = compute_selection_occurrence_highlights(&doc, &selections, 0, 0..3);
    assert_eq!(
        hits,
        vec![
            OccurrenceHighlight {
                line: 1,
                col_start: 4,
                col_end: 7,
            },
            OccurrenceHighlight {
                line: 2,
                col_start: 7,
                col_end: 10,
            },
        ]
    );
}

#[test]
fn skips_multiline_whitespace_and_empty_selections() {
    let doc = Document::from_text("alpha  beta\nalpha  beta\n");

    // Empty selection
    assert!(
        compute_selection_occurrence_highlights(&doc, &[Selection::new(0, 0)], 0, 0..2).is_empty()
    );
    // Whitespace-only selection
    assert!(
        compute_selection_occurrence_highlights(&doc, &[Selection::new(5, 7)], 0, 0..2).is_empty()
    );
    // Multi-line selection
    assert!(
        compute_selection_occurrence_highlights(&doc, &[Selection::new(7, 15)], 0, 0..2).is_empty()
    );
}

#[test]
fn respects_visible_range_and_multiple_selections() {
    let doc = Document::from_text("item\nitem\nitem\nitem\n");
    // Two cursors already selecting lines 0 and 2
    let selections = [Selection::new(0, 4), Selection::new(10, 14)];
    let hits = compute_selection_occurrence_highlights(&doc, &selections, 0, 0..3);
    assert_eq!(
        hits,
        vec![OccurrenceHighlight {
            line: 1,
            col_start: 0,
            col_end: 4,
        }]
    );
}

#[test]
fn handles_utf8_characters_accurately() {
    let doc = Document::from_text("let café = 1;\nreturn café + café;\n");
    // Select "café" on line 0 (chars 4..8)
    let selections = [Selection::new(4, 8)];
    let hits = compute_selection_occurrence_highlights(&doc, &selections, 0, 0..2);
    assert_eq!(
        hits,
        vec![
            OccurrenceHighlight {
                line: 1,
                col_start: 7,
                col_end: 11,
            },
            OccurrenceHighlight {
                line: 1,
                col_start: 14,
                col_end: 18,
            },
        ]
    );
}

#[test]
fn highlights_non_word_phrase_substring() {
    let doc = Document::from_text("a + b;\nc = a + b;\n");
    // Select "a + b" (chars 0..5)
    let selections = [Selection::new(0, 5)];
    let hits = compute_selection_occurrence_highlights(&doc, &selections, 0, 0..2);
    assert_eq!(
        hits,
        vec![OccurrenceHighlight {
            line: 1,
            col_start: 4,
            col_end: 9,
        }]
    );
}
