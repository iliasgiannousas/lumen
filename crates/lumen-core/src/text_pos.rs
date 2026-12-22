/// Converts a 0-based Unicode scalar (`char`) column on `line` into a UTF-16
/// code-unit column, clamping safely at the end of the line.
pub fn char_col_to_utf16(line: &str, char_col: usize) -> u32 {
    line.chars()
        .take(char_col)
        .map(|ch| ch.len_utf16())
        .sum::<usize>() as u32
}

/// Converts a 0-based UTF-16 code-unit column on `line` into a Unicode scalar
/// (`char`) column, clamping safely to line bounds (including mid-surrogate).
pub fn utf16_to_char_col(line: &str, utf16_col: u32) -> usize {
    let target = utf16_col as usize;
    let mut utf16_units = 0usize;
    let mut chars = 0usize;
    for ch in line.chars() {
        let len = ch.len_utf16();
        if utf16_units + len > target {
            break;
        }
        utf16_units += len;
        chars += 1;
    }
    chars
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utf16TextEdit {
    pub start_line: usize,
    pub start_utf16: u32,
    pub end_line: usize,
    pub end_utf16: u32,
    pub new_text: String,
}

impl Utf16TextEdit {
    pub fn new(
        start_line: usize,
        start_utf16: u32,
        end_line: usize,
        end_utf16: u32,
        new_text: impl Into<String>,
    ) -> Self {
        Self {
            start_line,
            start_utf16,
            end_line,
            end_utf16,
            new_text: new_text.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BatchEditMeta {
    pub edit_count: usize,
    pub old_char_len: usize,
    pub new_char_len: usize,
    pub cursor_before: usize,
    pub cursor_after: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResolvedEdit {
    start_char: usize,
    end_char: usize,
}

fn validate_and_resolve_edits(
    lines: &[&str],
    edits: &[Utf16TextEdit],
) -> Result<Vec<ResolvedEdit>, String> {
    let mut line_starts = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for line in lines {
        line_starts.push(acc);
        acc += line.chars().count() + 1;
    }
    let mut resolved = Vec::with_capacity(edits.len());
    for (idx, edit) in edits.iter().enumerate() {
        if edit.start_line >= lines.len() || edit.end_line >= lines.len() {
            return Err(format!("edit {idx} line out of bounds"));
        }
        let start_line = lines[edit.start_line];
        let end_line = lines[edit.end_line];
        let start_line_u16 = char_col_to_utf16(start_line, usize::MAX);
        let end_line_u16 = char_col_to_utf16(end_line, usize::MAX);
        if edit.start_utf16 > start_line_u16 || edit.end_utf16 > end_line_u16 {
            return Err(format!("edit {idx} UTF-16 column out of bounds"));
        }
        let start_col = utf16_to_char_col(start_line, edit.start_utf16);
        let end_col = utf16_to_char_col(end_line, edit.end_utf16);
        let start_char = line_starts[edit.start_line] + start_col;
        let end_char = line_starts[edit.end_line] + end_col;
        if end_char < start_char {
            return Err(format!("edit {idx} has end before start"));
        }
        resolved.push(ResolvedEdit {
            start_char,
            end_char,
        });
    }
    let mut check = resolved.clone();
    check.sort_by_key(|e| (e.start_char, e.end_char));
    for pair in check.windows(2) {
        if pair[1].start_char < pair[0].end_char {
            return Err("overlapping edits".to_string());
        }
    }
    Ok(resolved)
}

fn dominant_line_ending_is_crlf(content: &str) -> bool {
    let crlf = content.matches("\r\n").count();
    let lf = content.matches('\n').count().saturating_sub(crlf);
    crlf > 0 && crlf >= lf
}

fn char_to_byte_index(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

/// Applies UTF-16 edits to pure text, preserving the dominant original line ending
/// (`\r\n` vs `\n`) on output. Validates bounds and overlapping edits before editing.
pub fn apply_utf16_edits_to_str(content: &str, edits: &[Utf16TextEdit]) -> Result<String, String> {
    if edits.is_empty() {
        return Ok(content.to_string());
    }
    let use_crlf = dominant_line_ending_is_crlf(content);
    let normalized = crate::normalize_line_endings(content);
    let lines: Vec<&str> = normalized.split('\n').collect();
    let resolved = validate_and_resolve_edits(&lines, edits)?;
    let mut ordered: Vec<(usize, &Utf16TextEdit, ResolvedEdit)> = edits
        .iter()
        .enumerate()
        .zip(resolved.iter().copied())
        .map(|((i, edit), r)| (i, edit, r))
        .collect();
    ordered.sort_by_key(|(_, _, r)| std::cmp::Reverse((r.start_char, r.end_char)));
    let mut result = normalized;
    for (_, edit, resolved) in ordered {
        let start_byte = char_to_byte_index(&result, resolved.start_char);
        let end_byte = char_to_byte_index(&result, resolved.end_char);
        let replacement = crate::normalize_line_endings(&edit.new_text);
        result.replace_range(start_byte..end_byte, &replacement);
    }
    if use_crlf {
        Ok(result.replace('\n', "\r\n"))
    } else {
        Ok(result)
    }
}

/// Parses 1-based Go-to-Line input: `42`, `42:8`, `:42`, or `:42:8`.
pub fn parse_line_col_target(input: &str) -> Result<(usize, Option<usize>), &'static str> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("expected line or line:col");
    }
    let body = trimmed.strip_prefix(':').unwrap_or(trimmed);
    if body.is_empty() {
        return Err("expected line number");
    }
    let mut parts = body.split(':');
    let line_part = parts.next().unwrap_or("");
    let col_part = parts.next();
    if parts.next().is_some() {
        return Err("expected line or line:col");
    }
    if line_part.is_empty() || !line_part.chars().all(|c| c.is_ascii_digit()) {
        return Err("line must be a positive number");
    }
    let line: usize = line_part.parse().map_err(|_| "line is too large")?;
    if line == 0 {
        return Err("line must be >= 1");
    }
    let col = match col_part {
        Some(part) => {
            if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
                return Err("column must be a positive number");
            }
            let col: usize = part.parse().map_err(|_| "column is too large")?;
            if col == 0 {
                return Err("column must be >= 1");
            }
            Some(col)
        }
        None => None,
    };
    Ok((line, col))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_greek_and_emoji_surrogate_pairs() {
        // ASCII
        assert_eq!(char_col_to_utf16("hello", 0), 0);
        assert_eq!(char_col_to_utf16("hello", 3), 3);
        assert_eq!(char_col_to_utf16("hello", 99), 5);
        assert_eq!(utf16_to_char_col("hello", 3), 3);
        assert_eq!(utf16_to_char_col("hello", 99), 5);

        // Greek: each 2-byte UTF-8 char is 1 UTF-16 unit
        let greek = "// Ελληνικά";
        assert_eq!(char_col_to_utf16(greek, 3), 3);
        assert_eq!(char_col_to_utf16(greek, 5), 5);
        assert_eq!(utf16_to_char_col(greek, 5), 5);

        // Emoji: 4-byte UTF-8, 2 UTF-16 units
        let line = "aé🦀中";
        // char cols: a=0, é=1, 🦀=2, 中=3
        assert_eq!(char_col_to_utf16(line, 0), 0);
        assert_eq!(char_col_to_utf16(line, 1), 1);
        assert_eq!(char_col_to_utf16(line, 2), 2);
        assert_eq!(char_col_to_utf16(line, 3), 4); // after emoji surrogate pair
        assert_eq!(char_col_to_utf16(line, 4), 5);
        assert_eq!(char_col_to_utf16(line, 99), 5);

        assert_eq!(utf16_to_char_col(line, 0), 0);
        assert_eq!(utf16_to_char_col(line, 1), 1);
        assert_eq!(utf16_to_char_col(line, 2), 2);
        assert_eq!(utf16_to_char_col(line, 3), 2); // mid-surrogate clamps before emoji
        assert_eq!(utf16_to_char_col(line, 4), 3);
        assert_eq!(utf16_to_char_col(line, 5), 4);
        assert_eq!(utf16_to_char_col(line, 99), 4);
    }
    #[test]
    fn line_target_parser_edge_cases() {
        assert_eq!(parse_line_col_target("42"), Ok((42, None)));
        assert_eq!(parse_line_col_target("42:8"), Ok((42, Some(8))));
        assert_eq!(parse_line_col_target(":42"), Ok((42, None)));
        assert_eq!(parse_line_col_target(":42:8"), Ok((42, Some(8))));
        assert_eq!(parse_line_col_target("  :42:8  "), Ok((42, Some(8))));
        for bad in [
            "", " ", "0", "0:2", "1:0", "abc", "1:x", "1:2:3", "1:", ":", "-1",
        ] {
            assert!(
                parse_line_col_target(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn pure_text_batch_edits_preserve_crlf_and_utf16_safety() {
        let texts = [
            (
                "αβγ foo baz\nsecond foo line\n",
                vec![
                    Utf16TextEdit::new(0, 4, 0, 7, "bar"),
                    Utf16TextEdit::new(1, 7, 1, 10, "qux"),
                ],
            ),
            (
                "line1\r\nsecond foo\r\n",
                vec![Utf16TextEdit::new(1, 7, 1, 10, "bar")],
            ),
        ];
        let lf = apply_utf16_edits_to_str(texts[0].0, &texts[0].1).unwrap();
        assert_eq!(lf, "αβγ bar baz\nsecond qux line\n");
        let crlf = apply_utf16_edits_to_str(texts[1].0, &texts[1].1).unwrap();
        assert_eq!(crlf, "line1\r\nsecond bar\r\n");

        // Overlap rejection leaves input untouched at call site.
        let overlap = vec![
            Utf16TextEdit::new(0, 0, 0, 2, "x"),
            Utf16TextEdit::new(0, 1, 0, 3, "y"),
        ];
        assert!(apply_utf16_edits_to_str("abcdef", &overlap).is_err());
    }
}
