use grep_matcher::{Captures, Matcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use ropey::{Rope, RopeSlice};

use crate::Document;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InFileSearchOptions {
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub whole_word: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchSpan {
    pub char_start: usize,
    pub char_end: usize,
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
}

impl MatchSpan {
    pub const fn as_tuple(self) -> (usize, usize, usize, usize, usize) {
        (
            self.char_start,
            self.char_end,
            self.line,
            self.col_start,
            self.col_end,
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchState {
    query: String,
    options: InFileSearchOptions,
    regex_error: Option<String>,
    matches: Vec<MatchSpan>,
    active_index: Option<usize>,
}

impl SearchState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn options(&self) -> InFileSearchOptions {
        self.options
    }

    pub fn regex_error(&self) -> Option<&str> {
        self.regex_error.as_deref()
    }

    pub fn set_options(&mut self, options: InFileSearchOptions, rope: &Rope) {
        if self.options == options {
            return;
        }
        self.options = options;
        self.update_matches(rope);
    }

    pub fn set_case_sensitive(&mut self, case_sensitive: bool, rope: &Rope) {
        self.set_options(
            InFileSearchOptions {
                case_sensitive,
                ..self.options
            },
            rope,
        );
    }

    pub fn set_use_regex(&mut self, use_regex: bool, rope: &Rope) {
        self.set_options(
            InFileSearchOptions {
                use_regex,
                ..self.options
            },
            rope,
        );
    }

    pub fn set_whole_word(&mut self, whole_word: bool, rope: &Rope) {
        self.set_options(
            InFileSearchOptions {
                whole_word,
                ..self.options
            },
            rope,
        );
    }

    pub fn set_query(&mut self, query: &str, rope: &Rope) {
        self.query.clear();
        self.query.push_str(query);
        self.update_matches(rope);
    }

    fn build_matcher(&self, multiline: bool) -> Result<RegexMatcher, String> {
        RegexMatcherBuilder::new()
            .case_insensitive(!self.options.case_sensitive)
            .fixed_strings(!self.options.use_regex)
            .word(self.options.whole_word)
            .multi_line(multiline)
            .build(&self.query)
            .map_err(|err| err.to_string())
    }

    pub fn update_matches(&mut self, rope: &Rope) {
        self.matches.clear();
        self.regex_error = None;
        if self.query.is_empty() {
            self.active_index = None;
            return;
        }

        if self.options.case_sensitive || self.options.use_regex || self.options.whole_word {
            self.update_matches_with_grep_regex(rope);
            return;
        }

        let query_is_ascii = self.query.is_ascii();
        let folded_query: String = if query_is_ascii {
            self.query.to_ascii_lowercase()
        } else {
            self.query.to_lowercase()
        };

        if folded_query.is_empty() {
            self.active_index = None;
            return;
        }

        let mut folded_buf = String::new();
        let mut byte_to_orig_char = Vec::new();
        let mut is_orig_char_start = Vec::new();

        if !self.query.chars().any(is_line_break_char) {
            let mut line_buf = String::new();
            for line_idx in 0..rope.len_lines() {
                let slice = rope.line(line_idx);
                let usable_len = usable_line_len_chars(slice);
                if usable_len == 0 {
                    continue;
                }

                line_buf.clear();
                for chunk in slice.slice(..usable_len).chunks() {
                    line_buf.push_str(chunk);
                }

                let line_start_char = rope.line_to_char(line_idx);
                if query_is_ascii && line_buf.is_ascii() {
                    if line_buf.len() < folded_query.len() {
                        continue;
                    }
                    line_buf.make_ascii_lowercase();
                    let mut search_from = 0usize;
                    while let Some(rel) = line_buf[search_from..].find(&folded_query) {
                        let col_start = search_from + rel;
                        let col_end = col_start + folded_query.len();
                        self.matches.push(MatchSpan {
                            char_start: line_start_char + col_start,
                            char_end: line_start_char + col_end,
                            line: line_idx,
                            col_start,
                            col_end,
                        });
                        search_from = col_end;
                    }
                } else {
                    build_folded_mapping(
                        line_buf.chars(),
                        usable_len,
                        &mut folded_buf,
                        &mut byte_to_orig_char,
                        &mut is_orig_char_start,
                    );

                    if folded_buf.len() < folded_query.len() {
                        continue;
                    }

                    let mut search_from = 0usize;
                    while let Some(rel) = folded_buf[search_from..].find(&folded_query) {
                        let start_byte = search_from + rel;
                        let end_byte = start_byte + folded_query.len();
                        if is_orig_char_start[start_byte] && is_orig_char_start[end_byte] {
                            let col_start = byte_to_orig_char[start_byte];
                            let col_end = byte_to_orig_char[end_byte];
                            debug_assert!(col_start < col_end);
                            self.matches.push(MatchSpan {
                                char_start: line_start_char + col_start,
                                char_end: line_start_char + col_end,
                                line: line_idx,
                                col_start,
                                col_end,
                            });
                            search_from = end_byte;
                        } else {
                            let step = folded_buf[start_byte..]
                                .chars()
                                .next()
                                .map_or(1, char::len_utf8);
                            search_from = start_byte + step;
                        }
                    }
                }
            }
        } else {
            let total_chars = rope.len_chars();
            if total_chars > 0 {
                build_folded_mapping(
                    rope.chars(),
                    total_chars,
                    &mut folded_buf,
                    &mut byte_to_orig_char,
                    &mut is_orig_char_start,
                );

                if folded_buf.len() >= folded_query.len() {
                    let mut search_from = 0usize;
                    while let Some(rel) = folded_buf[search_from..].find(&folded_query) {
                        let start_byte = search_from + rel;
                        let end_byte = start_byte + folded_query.len();
                        if is_orig_char_start[start_byte] && is_orig_char_start[end_byte] {
                            let char_start = byte_to_orig_char[start_byte];
                            let char_end = byte_to_orig_char[end_byte];
                            let line = rope.char_to_line(char_start);
                            let line_start_char = rope.line_to_char(line);
                            let col_start = char_start - line_start_char;
                            let col_end = if rope.char_to_line(char_end) == line {
                                char_end - line_start_char
                            } else {
                                rope.line_to_char(line + 1) - line_start_char
                            };
                            self.matches.push(MatchSpan {
                                char_start,
                                char_end,
                                line,
                                col_start,
                                col_end,
                            });
                            search_from = end_byte;
                        } else {
                            let step = folded_buf[start_byte..]
                                .chars()
                                .next()
                                .map_or(1, char::len_utf8);
                            search_from = start_byte + step;
                        }
                    }
                }
            }
        }

        self.finalize_active_index();
    }

    fn update_matches_with_grep_regex(&mut self, rope: &Rope) {
        let is_multiline = self.query.chars().any(is_line_break_char)
            || (self.options.use_regex && self.query.contains("\\n"));
        let matcher = match self.build_matcher(is_multiline) {
            Ok(m) => m,
            Err(err) => {
                self.regex_error = Some(err);
                self.active_index = None;
                return;
            }
        };

        if is_multiline {
            let text = rope.to_string();
            let _ = matcher.find_iter(text.as_bytes(), |m| {
                let s = floor_char_boundary(&text, m.start().min(text.len()));
                let e = ceil_char_boundary(&text, m.end().min(text.len())).max(s);
                let char_start = rope.byte_to_char(s);
                let char_end = rope.byte_to_char(e);
                let line = rope.char_to_line(char_start);
                let line_start_char = rope.line_to_char(line);
                let col_start = char_start - line_start_char;
                let col_end = if rope.char_to_line(char_end) == line {
                    char_end - line_start_char
                } else {
                    rope.line_to_char(line + 1) - line_start_char
                };
                self.matches.push(MatchSpan {
                    char_start,
                    char_end,
                    line,
                    col_start,
                    col_end,
                });
                true
            });
        } else {
            let mut line_buf = String::new();
            for line_idx in 0..rope.len_lines() {
                let slice = rope.line(line_idx);
                let usable_len = usable_line_len_chars(slice);
                if usable_len == 0 && !self.options.use_regex {
                    continue;
                }
                line_buf.clear();
                for chunk in slice.slice(..usable_len).chunks() {
                    line_buf.push_str(chunk);
                }
                let line_start_char = rope.line_to_char(line_idx);
                let _ = matcher.find_iter(line_buf.as_bytes(), |m| {
                    let s = floor_char_boundary(&line_buf, m.start().min(line_buf.len()));
                    let e = ceil_char_boundary(&line_buf, m.end().min(line_buf.len())).max(s);
                    let col_start = line_buf[..s].chars().count();
                    let col_end = col_start + line_buf[s..e].chars().count();
                    self.matches.push(MatchSpan {
                        char_start: line_start_char + col_start,
                        char_end: line_start_char + col_end,
                        line: line_idx,
                        col_start,
                        col_end,
                    });
                    true
                });
            }
        }

        self.finalize_active_index();
    }

    fn finalize_active_index(&mut self) {
        if self.matches.is_empty() {
            self.active_index = None;
        } else if self
            .active_index
            .is_none_or(|idx| idx >= self.matches.len())
        {
            self.active_index = Some(0);
        }
    }

    pub fn expand_replacement(&self, matched_text: &str, replacement: &str) -> String {
        if !self.options.use_regex {
            return replacement.to_string();
        }
        let Ok(matcher) = self.build_matcher(true) else {
            return replacement.to_string();
        };
        expand_regex_replacement(&matcher, matched_text, replacement)
    }

    pub fn replace_match(&mut self, doc: &mut Document, replacement: &str) -> Option<MatchSpan> {
        let active = self.active_match()?;
        let start = active.char_start.min(doc.len_chars());
        let end = active.char_end.min(doc.len_chars()).max(start);
        let matched_text = doc.rope().slice(start..end).to_string();
        let expanded = self.expand_replacement(&matched_text, replacement);
        let new_cursor = start + expanded.chars().count();

        doc.replace_spans_atomic(vec![(start, end, expanded)], Some(new_cursor));
        self.update_matches(doc.rope());
        self.select_at_or_after(new_cursor)
    }

    pub fn replace_all(&mut self, doc: &mut Document, replacement: &str) -> usize {
        self.update_matches(doc.rope());
        if self.matches.is_empty() {
            return 0;
        }

        let matcher = if self.options.use_regex {
            self.build_matcher(true).ok()
        } else {
            None
        };

        let mut edits: Vec<(usize, usize, String)> = Vec::with_capacity(self.matches.len());
        let len = doc.len_chars();
        for m in &self.matches {
            let s = m.char_start.min(len);
            let e = m.char_end.min(len).max(s);
            let expanded = if let Some(ref matcher) = matcher {
                let matched_text = doc.rope().slice(s..e).to_string();
                expand_regex_replacement(matcher, &matched_text, replacement)
            } else {
                replacement.to_string()
            };
            edits.push((s, e, expanded));
        }

        let count = doc.replace_spans_atomic(edits, None);
        self.update_matches(doc.rope());
        count
    }

    pub fn select_at_or_after(&mut self, char_pos: usize) -> Option<MatchSpan> {
        if self.matches.is_empty() {
            self.active_index = None;
            return None;
        }
        let idx = self
            .matches
            .iter()
            .position(|m| m.char_start >= char_pos)
            .unwrap_or(0);
        self.active_index = Some(idx);
        Some(self.matches[idx])
    }

    pub fn next_match(&mut self) -> Option<MatchSpan> {
        if self.matches.is_empty() {
            self.active_index = None;
            return None;
        }
        let idx = match self.active_index {
            Some(i) => (i + 1) % self.matches.len(),
            None => 0,
        };
        self.active_index = Some(idx);
        Some(self.matches[idx])
    }

    pub fn prev_match(&mut self) -> Option<MatchSpan> {
        if self.matches.is_empty() {
            self.active_index = None;
            return None;
        }
        let idx = match self.active_index {
            Some(0) | None => self.matches.len() - 1,
            Some(i) => i - 1,
        };
        self.active_index = Some(idx);
        Some(self.matches[idx])
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn matches(&self) -> &[MatchSpan] {
        &self.matches
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active_index
    }

    pub fn active_match(&self) -> Option<MatchSpan> {
        self.active_index
            .and_then(|idx| self.matches.get(idx).copied())
    }

    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    pub fn counter_label(&self) -> String {
        match (self.active_index, self.matches.len()) {
            (Some(idx), total) if total > 0 && idx < total => format!("{}/{}", idx + 1, total),
            _ => "0/0".to_string(),
        }
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.regex_error = None;
        self.matches.clear();
        self.active_index = None;
    }
}

pub(crate) fn expand_regex_replacement(
    matcher: &RegexMatcher,
    matched_text: &str,
    replacement: &str,
) -> String {
    if !replacement.contains('$') {
        return replacement.to_string();
    }
    let mut caps = match matcher.new_captures() {
        Ok(c) => c,
        Err(_) => return replacement.to_string(),
    };
    let haystack = matched_text.as_bytes();
    let ok = matcher.captures(haystack, &mut caps).unwrap_or(false);
    if !ok {
        return replacement.to_string();
    }
    expand_captures_template(matched_text, &caps, replacement)
}

pub(crate) fn expand_captures_template<C: Captures>(
    haystack: &str,
    caps: &C,
    replacement: &str,
) -> String {
    let bytes = replacement.as_bytes();
    let mut out = String::with_capacity(replacement.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'$' {
                out.push('$');
                i += 2;
                continue;
            }
            if next.is_ascii_digit() {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if let Ok(idx) = std::str::from_utf8(&bytes[start..i])
                    .unwrap_or("0")
                    .parse::<usize>()
                    && let Some(m) = caps.get(idx)
                {
                    let s = m.start().min(haystack.len());
                    let e = m.end().min(haystack.len()).max(s);
                    if haystack.is_char_boundary(s) && haystack.is_char_boundary(e) {
                        out.push_str(&haystack[s..e]);
                    }
                }
                continue;
            }
            if next == b'{' {
                let save = i;
                i += 2;
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i > start && i < bytes.len() && bytes[i] == b'}' {
                    let idx = std::str::from_utf8(&bytes[start..i])
                        .unwrap_or("0")
                        .parse::<usize>()
                        .unwrap_or(0);
                    i += 1;
                    if let Some(m) = caps.get(idx) {
                        let s = m.start().min(haystack.len());
                        let e = m.end().min(haystack.len()).max(s);
                        if haystack.is_char_boundary(s) && haystack.is_char_boundary(e) {
                            out.push_str(&haystack[s..e]);
                        }
                    }
                    continue;
                }
                i = save;
            }
        }
        let rest = std::str::from_utf8(&bytes[i..]).unwrap_or("");
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            i += 1;
        }
    }
    out
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn build_folded_mapping(
    chars: impl Iterator<Item = char>,
    orig_char_len: usize,
    folded_buf: &mut String,
    byte_to_orig_char: &mut Vec<usize>,
    is_orig_char_start: &mut Vec<bool>,
) {
    folded_buf.clear();
    byte_to_orig_char.clear();
    is_orig_char_start.clear();

    for (orig_char_idx, ch) in chars.enumerate() {
        let mut first = true;
        for lc in ch.to_lowercase() {
            let utf8_len = lc.len_utf8();
            folded_buf.push(lc);
            for b in 0..utf8_len {
                byte_to_orig_char.push(orig_char_idx);
                is_orig_char_start.push(first && b == 0);
            }
            first = false;
        }
    }

    byte_to_orig_char.push(orig_char_len);
    is_orig_char_start.push(true);
}

fn usable_line_len_chars(slice: RopeSlice<'_>) -> usize {
    let len = slice.len_chars();
    if len >= 2 && slice.char(len - 2) == '\r' && slice.char(len - 1) == '\n' {
        len - 2
    } else if len >= 1 && is_line_break_char(slice.char(len - 1)) {
        len - 1
    } else {
        len
    }
}

fn is_line_break_char(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_ascii_and_wrapping() {
        let rope = Rope::from_str("Hello world\nHELLO again\nhello");
        let mut search = SearchState::new();
        search.set_query("hello", &rope);
        assert_eq!(search.match_count(), 3);
        assert_eq!(search.counter_label(), "1/3");
        assert_eq!(search.matches()[0].as_tuple(), (0, 5, 0, 0, 5));
        assert_eq!(search.matches()[1].as_tuple(), (12, 17, 1, 0, 5));
        assert_eq!(search.matches()[2].as_tuple(), (24, 29, 2, 0, 5));

        assert_eq!(search.next_match().unwrap().line, 1);
        assert_eq!(search.counter_label(), "2/3");
        assert_eq!(search.next_match().unwrap().line, 2);
        assert_eq!(search.next_match().unwrap().line, 0);
        assert_eq!(search.prev_match().unwrap().line, 2);
    }

    #[test]
    fn unicode_and_expansion_boundaries() {
        let rope = Rope::from_str("🦀 CAFÉ İstanbul İ");
        let mut search = SearchState::new();

        search.set_query("café", &rope);
        assert_eq!(search.match_count(), 1);
        let m = search.matches()[0];
        assert_eq!(rope.slice(m.char_start..m.char_end).to_string(), "CAFÉ");

        // Searching "i" must NOT match inside expanded 'İ' ("i\u{0307}").
        search.set_query("i", &rope);
        assert_eq!(search.match_count(), 0);
        assert_eq!(search.counter_label(), "0/0");

        // Searching "İ" matches both 'İ' scalars cleanly.
        search.set_query("İ", &rope);
        assert_eq!(search.match_count(), 2);
        for m in search.matches() {
            assert_eq!(rope.slice(m.char_start..m.char_end).to_string(), "İ");
        }
    }
}
