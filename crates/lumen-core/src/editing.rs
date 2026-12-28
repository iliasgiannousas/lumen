use tree_sitter::Node;

use crate::selection::Selection;
use crate::syntax::Language;
use crate::undo::EditOp;
use crate::{Document, normalize_line_endings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentTokens {
    pub line: Option<&'static str>,
    pub block: Option<(&'static str, &'static str)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseTransform {
    Uppercase,
    Lowercase,
    Titlecase,
    SnakeCase,
    CamelCase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SelLineCoords {
    anchor_line: usize,
    anchor_col: usize,
    head_line: usize,
    head_col: usize,
    is_primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Whitespace,
    LineBreak,
    Punct,
}

fn classify_char(ch: char) -> CharClass {
    if Document::is_line_break_char(ch) {
        CharClass::LineBreak
    } else if ch.is_whitespace() {
        CharClass::Whitespace
    } else if Document::is_word_char(ch) {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

impl Language {
    pub const fn comment_tokens(self) -> CommentTokens {
        match self {
            Self::Rust
            | Self::Php
            | Self::JavaScript
            | Self::TypeScript
            | Self::Tsx
            | Self::Go
            | Self::C
            | Self::Cpp
            | Self::Java
            | Self::CSharp => CommentTokens {
                line: Some("//"),
                block: Some(("/*", "*/")),
            },
            Self::Toml | Self::Python | Self::Bash | Self::Yaml => CommentTokens {
                line: Some("#"),
                block: None,
            },
            Self::Ruby => CommentTokens {
                line: Some("#"),
                block: Some(("=begin", "=end")),
            },
            Self::Html | Self::Markdown => CommentTokens {
                line: None,
                block: Some(("<!--", "-->")),
            },
            Self::Css => CommentTokens {
                line: None,
                block: Some(("/*", "*/")),
            },
            Self::Json | Self::PlainText => CommentTokens {
                line: None,
                block: None,
            },
        }
    }
}

impl Document {
    fn line_ending_str_at(&self, line_idx: usize) -> String {
        let Some(slice) = self.rope.get_line(line_idx) else {
            return String::new();
        };
        let usable = Self::usable_line_len_chars(slice);
        slice.slice(usable..).to_string()
    }

    fn effective_eol_str(&self) -> &'static str {
        self.line_ending.as_str()
    }

    fn word_left_head(&self, head: usize) -> usize {
        let mut pos = head.min(self.rope.len_chars());
        if pos == 0 {
            return 0;
        }
        // If immediately preceded by a line break, cross it atomically.
        if Self::is_line_break_char(self.rope.char(pos - 1)) {
            if pos >= 2 && self.rope.char(pos - 2) == '\r' && self.rope.char(pos - 1) == '\n' {
                return pos - 2;
            }
            return pos - 1;
        }
        // Skip horizontal whitespace.
        while pos > 0 && classify_char(self.rope.char(pos - 1)) == CharClass::Whitespace {
            pos -= 1;
        }
        if pos == 0 {
            return 0;
        }
        let target_class = classify_char(self.rope.char(pos - 1));
        if target_class == CharClass::LineBreak {
            return pos;
        }
        while pos > 0 && classify_char(self.rope.char(pos - 1)) == target_class {
            pos -= 1;
        }
        pos
    }

    fn word_right_head(&self, head: usize) -> usize {
        let len = self.rope.len_chars();
        let mut pos = head.min(len);
        if pos >= len {
            return len;
        }
        // If at a line break, cross it atomically.
        if Self::is_line_break_char(self.rope.char(pos)) {
            if pos + 1 < len && self.rope.char(pos) == '\r' && self.rope.char(pos + 1) == '\n' {
                return pos + 2;
            }
            return pos + 1;
        }
        // Skip horizontal whitespace.
        while pos < len && classify_char(self.rope.char(pos)) == CharClass::Whitespace {
            pos += 1;
        }
        if pos >= len {
            return len;
        }
        let target_class = classify_char(self.rope.char(pos));
        if target_class == CharClass::LineBreak {
            return pos;
        }
        while pos < len && classify_char(self.rope.char(pos)) == target_class {
            pos += 1;
        }
        pos
    }

    pub fn move_word_left(&mut self) {
        self.move_word_left_with_selection(false);
    }

    pub fn move_word_right(&mut self) {
        self.move_word_right_with_selection(false);
    }

    pub fn move_word_left_with_selection(&mut self, extend_selection: bool) {
        let items: Vec<(Selection, Option<usize>, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let new_head = self.word_left_head(sel.head);
                let new_sel = if extend_selection {
                    Selection::new(sel.anchor, new_head)
                } else {
                    Selection::caret(new_head)
                };
                (new_sel, None, idx == self.primary_index)
            })
            .collect();
        self.commit_items(items);
        self.undo_history.break_coalesce();
    }

    pub fn move_word_right_with_selection(&mut self, extend_selection: bool) {
        let items: Vec<(Selection, Option<usize>, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let new_head = self.word_right_head(sel.head);
                let new_sel = if extend_selection {
                    Selection::new(sel.anchor, new_head)
                } else {
                    Selection::caret(new_head)
                };
                (new_sel, None, idx == self.primary_index)
            })
            .collect();
        self.commit_items(items);
        self.undo_history.break_coalesce();
    }

    pub fn delete_word_left(&mut self) {
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut ranges: Vec<(usize, usize, bool)> = Vec::with_capacity(before_sels.len());
        for (idx, sel) in before_sels.iter().enumerate() {
            let is_primary = idx == before_primary;
            let (s, e) = if sel.is_empty() {
                let target = self.word_left_head(sel.head);
                (target, sel.head)
            } else {
                sel.range()
            };
            ranges.push((s, e, is_primary));
        }
        self.delete_char_ranges(ranges, before_sels, before_primary);
    }

    pub fn delete_word_right(&mut self) {
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut ranges: Vec<(usize, usize, bool)> = Vec::with_capacity(before_sels.len());
        for (idx, sel) in before_sels.iter().enumerate() {
            let is_primary = idx == before_primary;
            let (s, e) = if sel.is_empty() {
                let target = self.word_right_head(sel.head);
                (sel.head, target)
            } else {
                sel.range()
            };
            ranges.push((s, e, is_primary));
        }
        self.delete_char_ranges(ranges, before_sels, before_primary);
    }

    fn delete_char_ranges(
        &mut self,
        mut ranges: Vec<(usize, usize, bool)>,
        before_sels: Vec<Selection>,
        before_primary: usize,
    ) {
        if !ranges.iter().any(|(s, e, _)| e > s) {
            return;
        }
        ranges.sort_by_key(|(s, e, _)| (*s, *e));
        let mut merged: Vec<(usize, usize, bool)> = Vec::with_capacity(ranges.len());
        for (s, e, is_primary) in ranges {
            if let Some(last) = merged.last_mut()
                && s <= last.1
            {
                last.1 = last.1.max(e);
                last.2 |= is_primary;
                continue;
            }
            merged.push((s, e, is_primary));
        }

        let mut delta: isize = 0;
        let mut new_items = Vec::with_capacity(merged.len());
        for (s, e, is_primary) in &merged {
            let new_pos = ((*s as isize) + delta).max(0) as usize;
            delta -= (*e - *s) as isize;
            new_items.push((Selection::caret(new_pos), None, *is_primary));
        }

        let mut ops = Vec::new();
        for (s, e, _) in merged.iter().rev() {
            if *e > *s {
                let del_op = EditOp {
                    pos_char: *s,
                    text: self.rope.slice(*s..*e).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
        }
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
    }

    /// Resolves comment tokens at `char_pos`, accounting for embedded tree-sitter regions
    /// (HTML `<script>`/`<style>`, JSX, PHP HTML regions).
    pub fn comment_tokens_at(&self, char_pos: usize) -> CommentTokens {
        let fallback = self.language.comment_tokens();
        let Some(tree) = self.syntax_tree.as_ref() else {
            return fallback;
        };
        let byte_pos = self.rope.char_to_byte(char_pos.min(self.rope.len_chars()));
        let mut cur = tree
            .root_node()
            .descendant_for_byte_range(byte_pos, byte_pos);
        while let Some(node) = cur {
            let kind = node.kind();
            match self.language {
                Language::Html => {
                    if kind == "script_element" {
                        return Language::JavaScript.comment_tokens();
                    }
                    if kind == "style_element" {
                        return Language::Css.comment_tokens();
                    }
                }
                Language::JavaScript | Language::Tsx => {
                    if kind == "jsx_element" || kind == "jsx_fragment" || kind == "jsx_text" {
                        return CommentTokens {
                            line: None,
                            block: Some(("{/*", "*/}")),
                        };
                    }
                    if kind == "jsx_expression" {
                        return fallback;
                    }
                }
                Language::Php if kind == "text" => {
                    return Language::Html.comment_tokens();
                }
                _ => {}
            }
            cur = node.parent();
        }
        fallback
    }

    fn selection_line_range(&self, sel: Selection) -> (usize, usize) {
        let (start, end) = sel.range();
        let start_line = self.rope.char_to_line(start);
        let mut end_line = self.rope.char_to_line(end);
        if end > start && end_line > start_line && end == self.rope.line_to_char(end_line) {
            end_line -= 1;
        }
        (start_line, end_line)
    }

    fn merged_line_ranges(&self) -> Vec<(usize, usize)> {
        let mut ranges: Vec<(usize, usize)> = self
            .selections
            .iter()
            .map(|&sel| self.selection_line_range(sel))
            .collect();
        ranges.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
        for (s, e) in ranges {
            if let Some(last) = merged.last_mut()
                && s <= last.1 + 1
            {
                last.1 = last.1.max(e);
                continue;
            }
            merged.push((s, e));
        }
        merged
    }

    pub fn toggle_line_comment(&mut self) -> bool {
        let ranges = self.merged_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let primary_pos = self.primary_selection().min();
        let tokens = self.comment_tokens_at(primary_pos);

        if let Some(prefix) = tokens.line {
            let before_sels = self.selections.clone();
            let before_primary = self.primary_index;
            let mut ops: Vec<EditOp> = Vec::new();
            let mut line_deltas: Vec<(usize, usize, isize)> = Vec::new(); // (line_idx, edit_col_char, delta_chars)

            for &(start_line, end_line) in ranges.iter().rev() {
                let mut non_empty_lines = Vec::new();
                for line_idx in start_line..=end_line {
                    let line = self.line_str(line_idx).unwrap_or_default();
                    if !line.trim().is_empty() {
                        non_empty_lines.push(line_idx);
                    }
                }
                let target_lines: Vec<usize> = if non_empty_lines.is_empty() {
                    (start_line..=end_line).collect()
                } else {
                    non_empty_lines
                };

                let all_commented = target_lines.iter().all(|&line_idx| {
                    let line = self.line_str(line_idx).unwrap_or_default();
                    line.trim_start().starts_with(prefix)
                });

                if all_commented {
                    for &line_idx in target_lines.iter().rev() {
                        let line = self.line_str(line_idx).unwrap_or_default();
                        let leading_chars =
                            line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
                        let leading_bytes = char_idx_to_byte(&line, leading_chars);
                        let rest = &line[leading_bytes..];
                        if let Some(after_prefix) = rest.strip_prefix(prefix) {
                            let prefix_chars = prefix.chars().count();
                            let remove_space = usize::from(after_prefix.starts_with(' '));
                            let remove_chars = prefix_chars + remove_space;
                            let pos_char = self.rope.line_to_char(line_idx) + leading_chars;
                            let removed = self
                                .rope
                                .slice(pos_char..pos_char + remove_chars)
                                .to_string();
                            let del_op = EditOp {
                                pos_char,
                                text: removed,
                                is_insert: false,
                            };
                            self.apply_edit_op(&del_op, false);
                            ops.push(del_op);
                            line_deltas.push((line_idx, leading_chars, -(remove_chars as isize)));
                        }
                    }
                } else {
                    let min_indent = target_lines
                        .iter()
                        .map(|&line_idx| {
                            let line = self.line_str(line_idx).unwrap_or_default();
                            line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
                        })
                        .min()
                        .unwrap_or(0);
                    let insert_text = format!("{prefix} ");
                    let insert_chars = insert_text.chars().count();
                    for &line_idx in target_lines.iter().rev() {
                        let line_len = self.line_len_chars(line_idx);
                        let col = min_indent.min(line_len);
                        let pos_char = self.rope.line_to_char(line_idx) + col;
                        let ins_op = EditOp {
                            pos_char,
                            text: insert_text.clone(),
                            is_insert: true,
                        };
                        self.apply_edit_op(&ins_op, true);
                        ops.push(ins_op);
                        line_deltas.push((line_idx, col, insert_chars as isize));
                    }
                }
            }

            if ops.is_empty() {
                return false;
            }
            // Adjust selections cleanly based on per-line deltas.
            let new_items =
                self.adjust_selections_after_line_ops(&before_sels, before_primary, &ops);
            self.commit_items(new_items);
            self.undo_history.record_with_selections(
                ops,
                before_sels,
                before_primary,
                self.selections.clone(),
                self.primary_index,
                false,
            );
            self.dirty = self.undo_history.is_dirty();
            return true;
        }

        if let Some((open, close)) = tokens.block {
            let before_sels = self.selections.clone();
            let before_primary = self.primary_index;
            let mut ops: Vec<EditOp> = Vec::new();
            for &(start_line, end_line) in ranges.iter().rev() {
                let block_start = self.rope.line_to_char(start_line);
                let block_end = self.rope.line_to_char(end_line) + self.line_len_chars(end_line);
                let slice_text = self.rope.slice(block_start..block_end).to_string();
                let trimmed = slice_text.trim();
                if trimmed.starts_with(open)
                    && trimmed.ends_with(close)
                    && trimmed.len() >= open.len() + close.len()
                {
                    // Uncomment block around lines.
                    let leading_ws_bytes = slice_text.len() - slice_text.trim_start().len();
                    let open_char = block_start + slice_text[..leading_ws_bytes].chars().count();
                    let open_chars = open.chars().count();
                    let trailing_ws_bytes = slice_text.len() - slice_text.trim_end().len();
                    let close_end_char = block_end
                        - slice_text[slice_text.len() - trailing_ws_bytes..]
                            .chars()
                            .count();
                    let close_chars = close.chars().count();
                    let close_start_char = close_end_char - close_chars;

                    let has_space_before_close = close_start_char > open_char + open_chars
                        && self.rope.char(close_start_char - 1) == ' ';
                    let c_del_start = close_start_char - usize::from(has_space_before_close);
                    let del_close = EditOp {
                        pos_char: c_del_start,
                        text: self.rope.slice(c_del_start..close_end_char).to_string(),
                        is_insert: false,
                    };
                    self.apply_edit_op(&del_close, false);
                    ops.push(del_close);

                    let has_space_after_open = open_char + open_chars < c_del_start
                        && open_char + open_chars < self.rope.len_chars()
                        && self.rope.char(open_char + open_chars) == ' ';
                    let o_del_end = open_char + open_chars + usize::from(has_space_after_open);
                    let del_open = EditOp {
                        pos_char: open_char,
                        text: self.rope.slice(open_char..o_del_end).to_string(),
                        is_insert: false,
                    };
                    self.apply_edit_op(&del_open, false);
                    ops.push(del_open);
                } else {
                    let ins_close = EditOp {
                        pos_char: block_end,
                        text: format!(" {close}"),
                        is_insert: true,
                    };
                    self.apply_edit_op(&ins_close, true);
                    ops.push(ins_close);

                    let ins_open = EditOp {
                        pos_char: block_start,
                        text: format!("{open} "),
                        is_insert: true,
                    };
                    self.apply_edit_op(&ins_open, true);
                    ops.push(ins_open);
                }
            }
            if ops.is_empty() {
                return false;
            }
            let new_items =
                self.adjust_selections_after_line_ops(&before_sels, before_primary, &ops);
            self.commit_items(new_items);
            self.undo_history.record_with_selections(
                ops,
                before_sels,
                before_primary,
                self.selections.clone(),
                self.primary_index,
                false,
            );
            self.dirty = self.undo_history.is_dirty();
            return true;
        }

        false
    }

    pub fn toggle_block_comment(&mut self) -> bool {
        let primary_pos = self.primary_selection().min();
        let tokens = self.comment_tokens_at(primary_pos);
        let Some((open, close)) = tokens.block else {
            return false;
        };
        let open_chars = open.chars().count();
        let close_chars = close.chars().count();

        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut sorted: Vec<(usize, usize, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (a, b) = s.range();
                (a, b, i == before_primary)
            })
            .collect();
        sorted.sort_by_key(|&(a, b, _)| (a, b));

        struct BlockSpec {
            start: usize,
            end: usize,
            new_text: String,
            is_caret: bool,
            caret_offset: usize,
            is_primary: bool,
        }

        let mut specs: Vec<BlockSpec> = Vec::with_capacity(sorted.len());
        for &(start, end, is_primary) in &sorted {
            if start == end {
                if let Some((c_start, c_end)) =
                    self.find_enclosing_block_comment(start, open, close)
                {
                    let inner_raw = self
                        .rope
                        .slice(c_start + open_chars..c_end - close_chars)
                        .to_string();
                    let inner_trim = inner_raw
                        .strip_prefix(' ')
                        .unwrap_or(&inner_raw)
                        .strip_suffix(' ')
                        .unwrap_or_else(|| inner_raw.strip_prefix(' ').unwrap_or(&inner_raw))
                        .to_string();
                    let caret_offset = (start.saturating_sub(
                        c_start + open_chars + usize::from(inner_raw.starts_with(' ')),
                    ))
                    .min(inner_trim.chars().count());
                    specs.push(BlockSpec {
                        start: c_start,
                        end: c_end,
                        new_text: inner_trim,
                        is_caret: true,
                        caret_offset,
                        is_primary,
                    });
                } else {
                    let wrapped = format!("{open}  {close}");
                    specs.push(BlockSpec {
                        start,
                        end,
                        new_text: wrapped,
                        is_caret: true,
                        caret_offset: open_chars + 1,
                        is_primary,
                    });
                }
            } else {
                let selected = self.rope.slice(start..end).to_string();
                let trimmed = selected.trim();
                let new_text = if trimmed.starts_with(open)
                    && trimmed.ends_with(close)
                    && trimmed.len() >= open.len() + close.len()
                {
                    let lead_ws = selected.len() - selected.trim_start().len();
                    let trail_ws = selected.len() - selected.trim_end().len();
                    let inner =
                        &selected[lead_ws + open.len()..selected.len() - trail_ws - close.len()];
                    let inner_stripped = inner
                        .strip_prefix(' ')
                        .unwrap_or(inner)
                        .strip_suffix(' ')
                        .unwrap_or_else(|| inner.strip_prefix(' ').unwrap_or(inner));
                    format!(
                        "{}{}{}",
                        &selected[..lead_ws],
                        inner_stripped,
                        &selected[selected.len() - trail_ws..]
                    )
                } else {
                    format!("{open} {selected} {close}")
                };
                specs.push(BlockSpec {
                    start,
                    end,
                    new_text,
                    is_caret: false,
                    caret_offset: 0,
                    is_primary,
                });
            }
        }

        // Deduplicate overlapping specs (e.g. two carets inside the same block comment).
        specs.sort_by_key(|s| (s.start, s.end));
        let mut deduped: Vec<BlockSpec> = Vec::with_capacity(specs.len());
        for spec in specs {
            if let Some(last) = deduped.last_mut()
                && spec.start < last.end
            {
                last.is_primary |= spec.is_primary;
                continue;
            }
            deduped.push(spec);
        }

        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> =
            Vec::with_capacity(deduped.len());
        for spec in &deduped {
            let adj_s = ((spec.start as isize) + delta).max(0) as usize;
            let ins_chars = spec.new_text.chars().count();
            delta += ins_chars as isize - (spec.end - spec.start) as isize;
            let sel = if spec.is_caret {
                Selection::caret(adj_s + spec.caret_offset)
            } else {
                Selection::new(adj_s, adj_s + ins_chars)
            };
            new_items.push((sel, None, spec.is_primary));
        }

        let mut ops: Vec<EditOp> = Vec::new();
        for spec in deduped.iter().rev() {
            if spec.end > spec.start {
                let del_op = EditOp {
                    pos_char: spec.start,
                    text: self.rope.slice(spec.start..spec.end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
            if !spec.new_text.is_empty() {
                let ins_op = EditOp {
                    pos_char: spec.start,
                    text: spec.new_text.clone(),
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }

        if ops.is_empty() {
            return false;
        }
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    fn find_enclosing_block_comment(
        &self,
        char_pos: usize,
        open: &str,
        close: &str,
    ) -> Option<(usize, usize)> {
        let text = self.rope.to_string();
        let byte_pos = self.rope.char_to_byte(char_pos.min(self.rope.len_chars()));
        let before = &text[..byte_pos];
        let open_byte = before.rfind(open)?;
        // Make sure there isn't a closing token between open_byte and byte_pos.
        if before[open_byte + open.len()..].contains(close) {
            return None;
        }
        let after = &text[open_byte + open.len()..];
        let rel_close = after.find(close)?;
        let close_end_byte = open_byte + open.len() + rel_close + close.len();
        if close_end_byte < byte_pos {
            return None;
        }
        Some((
            self.rope.byte_to_char(open_byte),
            self.rope.byte_to_char(close_end_byte),
        ))
    }

    fn adjust_selections_after_line_ops(
        &self,
        before_sels: &[Selection],
        before_primary: usize,
        ops: &[EditOp],
    ) -> Vec<(Selection, Option<usize>, bool)> {
        let shift_pos = |mut pos: usize, bias_right: bool| -> usize {
            for op in ops {
                let delta = op.text.chars().count();
                if op.is_insert {
                    if op.pos_char < pos || (bias_right && op.pos_char == pos) {
                        pos += delta;
                    }
                } else if op.pos_char < pos {
                    let end = op.pos_char + delta;
                    if pos <= end {
                        pos = op.pos_char;
                    } else {
                        pos -= delta;
                    }
                }
            }
            pos.min(self.rope.len_chars())
        };
        before_sels
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let (a, b) = if sel.is_empty() {
                    let p = shift_pos(sel.head, true);
                    (p, p)
                } else {
                    let a_shifted = shift_pos(sel.anchor, sel.anchor > sel.head);
                    let b_shifted = shift_pos(sel.head, sel.head > sel.anchor);
                    (a_shifted, b_shifted)
                };
                (Selection::new(a, b), None, idx == before_primary)
            })
            .collect()
    }

    pub fn move_lines_up(&mut self) -> bool {
        let ranges = self.merged_line_ranges();
        if ranges.is_empty() || ranges[0].0 == 0 {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let eol = self.effective_eol_str().to_string();
        let total_lines = self.len_lines();

        let mut lines: Vec<String> = (0..total_lines)
            .map(|i| self.line_str(i).unwrap_or_default())
            .collect();
        let line_eols: Vec<String> = (0..total_lines)
            .map(|i| self.line_ending_str_at(i))
            .collect();

        // Map original line index -> new line index.
        let mut perm: Vec<usize> = (0..total_lines).collect();
        for &(start_line, end_line) in &ranges {
            if start_line == 0 {
                continue;
            }
            let swap_line = start_line - 1;
            let moved_above = lines.remove(swap_line);
            lines.insert(end_line, moved_above);
            let moved_idx = perm.remove(swap_line);
            perm.insert(end_line, moved_idx);
        }

        let mut new_text = String::new();
        for i in 0..lines.len() {
            new_text.push_str(&lines[i]);
            if i + 1 < lines.len() {
                if !line_eols[i].is_empty() {
                    new_text.push_str(&line_eols[i]);
                } else {
                    new_text.push_str(&eol);
                }
            } else if !line_eols[i].is_empty() {
                new_text.push_str(&line_eols[i]);
            }
        }

        let mut inv = vec![0usize; total_lines];
        for (new_idx, &old_idx) in perm.iter().enumerate() {
            inv[old_idx] = new_idx;
        }

        let sel_coords: Vec<SelLineCoords> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let al = self.rope.char_to_line(s.anchor);
                let ac = s.anchor - self.rope.line_to_char(al);
                let hl = self.rope.char_to_line(s.head);
                let hc = s.head - self.rope.line_to_char(hl);
                SelLineCoords {
                    anchor_line: inv[al],
                    anchor_col: ac,
                    head_line: inv[hl],
                    head_col: hc,
                    is_primary: idx == before_primary,
                }
            })
            .collect();

        self.replace_all_text_undoable(&new_text);
        let items: Vec<(Selection, Option<usize>, bool)> = sel_coords
            .into_iter()
            .map(|c| {
                let a = self.rope.line_to_char(c.anchor_line)
                    + c.anchor_col.min(self.line_len_chars(c.anchor_line));
                let h = self.rope.line_to_char(c.head_line)
                    + c.head_col.min(self.line_len_chars(c.head_line));
                (Selection::new(a, h), None, c.is_primary)
            })
            .collect();
        self.commit_items_updating_last_undo(items);
        true
    }

    pub fn move_lines_down(&mut self) -> bool {
        let ranges = self.merged_line_ranges();
        let total_lines = self.len_lines();
        if ranges.is_empty() || ranges.last().is_some_and(|r| r.1 + 1 >= total_lines) {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let eol = self.effective_eol_str().to_string();

        let mut lines: Vec<String> = (0..total_lines)
            .map(|i| self.line_str(i).unwrap_or_default())
            .collect();
        let line_eols: Vec<String> = (0..total_lines)
            .map(|i| self.line_ending_str_at(i))
            .collect();

        let mut perm: Vec<usize> = (0..total_lines).collect();
        for &(start_line, end_line) in ranges.iter().rev() {
            if end_line + 1 >= total_lines {
                continue;
            }
            let swap_line = end_line + 1;
            let moved_below = lines.remove(swap_line);
            lines.insert(start_line, moved_below);
            let moved_idx = perm.remove(swap_line);
            perm.insert(start_line, moved_idx);
        }

        let mut new_text = String::new();
        for i in 0..lines.len() {
            new_text.push_str(&lines[i]);
            if i + 1 < lines.len() {
                if !line_eols[i].is_empty() {
                    new_text.push_str(&line_eols[i]);
                } else {
                    new_text.push_str(&eol);
                }
            } else if !line_eols[i].is_empty() {
                new_text.push_str(&line_eols[i]);
            }
        }

        let mut inv = vec![0usize; total_lines];
        for (new_idx, &old_idx) in perm.iter().enumerate() {
            inv[old_idx] = new_idx;
        }

        let sel_coords: Vec<SelLineCoords> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let al = self.rope.char_to_line(s.anchor);
                let ac = s.anchor - self.rope.line_to_char(al);
                let hl = self.rope.char_to_line(s.head);
                let hc = s.head - self.rope.line_to_char(hl);
                SelLineCoords {
                    anchor_line: inv[al],
                    anchor_col: ac,
                    head_line: inv[hl],
                    head_col: hc,
                    is_primary: idx == before_primary,
                }
            })
            .collect();

        self.replace_all_text_undoable(&new_text);
        let items: Vec<(Selection, Option<usize>, bool)> = sel_coords
            .into_iter()
            .map(|c| {
                let a = self.rope.line_to_char(c.anchor_line)
                    + c.anchor_col.min(self.line_len_chars(c.anchor_line));
                let h = self.rope.line_to_char(c.head_line)
                    + c.head_col.min(self.line_len_chars(c.head_line));
                (Selection::new(a, h), None, c.is_primary)
            })
            .collect();
        self.commit_items_updating_last_undo(items);
        true
    }

    pub fn duplicate_lines_down(&mut self) -> bool {
        let ranges = self.merged_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let eol = self.effective_eol_str().to_string();

        // Record line/col coordinates relative to line ranges.
        let sel_coords: Vec<SelLineCoords> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let al = self.rope.char_to_line(s.anchor);
                let ac = s.anchor - self.rope.line_to_char(al);
                let hl = self.rope.char_to_line(s.head);
                let hc = s.head - self.rope.line_to_char(hl);
                SelLineCoords {
                    anchor_line: al,
                    anchor_col: ac,
                    head_line: hl,
                    head_col: hc,
                    is_primary: idx == before_primary,
                }
            })
            .collect();

        let mut ops: Vec<EditOp> = Vec::new();
        for &(start_line, end_line) in ranges.iter().rev() {
            let block_start = self.rope.line_to_char(start_line);
            let end_line_start = self.rope.line_to_char(end_line);
            let end_line_full_end = end_line_start + self.rope.line(end_line).len_chars();
            let block_slice = self.rope.slice(block_start..end_line_full_end).to_string();
            let end_eol = self.line_ending_str_at(end_line);
            let insert_text = if end_eol.is_empty() {
                format!("{eol}{block_slice}")
            } else {
                block_slice
            };
            let ins_op = EditOp {
                pos_char: end_line_full_end,
                text: insert_text,
                is_insert: true,
            };
            self.apply_edit_op(&ins_op, true);
            ops.push(ins_op);
        }

        // Shift selections down onto their duplicated copy.
        let shift_line = |line: usize| -> usize {
            let mut added = 0usize;
            for &(s, e) in &ranges {
                let count = e - s + 1;
                if line >= s && line <= e {
                    added += count;
                    break;
                } else if line > e {
                    added += count;
                }
            }
            (line + added).min(self.len_lines().saturating_sub(1))
        };

        let items: Vec<(Selection, Option<usize>, bool)> = sel_coords
            .into_iter()
            .map(|c| {
                let nal = shift_line(c.anchor_line);
                let nhl = shift_line(c.head_line);
                let a = self.rope.line_to_char(nal) + c.anchor_col.min(self.line_len_chars(nal));
                let h = self.rope.line_to_char(nhl) + c.head_col.min(self.line_len_chars(nhl));
                (Selection::new(a, h), None, c.is_primary)
            })
            .collect();
        self.commit_items(items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn delete_lines(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        let ranges = self.merged_line_ranges();
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let total_lines = self.len_lines();

        let sel_coords: Vec<(usize, usize, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let hl = self.rope.char_to_line(s.head);
                let hc = s.head - self.rope.line_to_char(hl);
                (hl, hc, idx == before_primary)
            })
            .collect();

        let mut ops: Vec<EditOp> = Vec::new();
        for &(start_line, end_line) in ranges.iter().rev() {
            let mut del_start = self.rope.line_to_char(start_line);
            let mut del_end =
                self.rope.line_to_char(end_line) + self.rope.line(end_line).len_chars();
            if end_line + 1 == total_lines
                && start_line > 0
                && self.line_ending_str_at(end_line).is_empty()
            {
                let prev_eol_len = self.line_ending_str_at(start_line - 1).chars().count();
                del_start = del_start.saturating_sub(prev_eol_len);
                del_end = self.rope.len_chars();
            }
            if del_end > del_start {
                let del_op = EditOp {
                    pos_char: del_start,
                    text: self.rope.slice(del_start..del_end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
        }
        if ops.is_empty() {
            return false;
        }

        let new_total = self.len_lines();
        let items: Vec<(Selection, Option<usize>, bool)> = sel_coords
            .into_iter()
            .map(|(hl, hc, is_primary)| {
                let removed_before: usize = ranges
                    .iter()
                    .filter(|&&(s, _)| s < hl)
                    .map(|&(s, e)| {
                        let overlap_end = e.min(hl.saturating_sub(1));
                        overlap_end.saturating_sub(s) + 1
                    })
                    .sum();
                let target_line = hl
                    .saturating_sub(removed_before)
                    .min(new_total.saturating_sub(1));
                let pos =
                    self.rope.line_to_char(target_line) + hc.min(self.line_len_chars(target_line));
                (Selection::caret(pos), None, is_primary)
            })
            .collect();
        self.commit_items(items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn join_lines(&mut self) -> bool {
        let total_lines = self.len_lines();
        if total_lines <= 1 {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let ranges = self.merged_line_ranges();
        let mut ops: Vec<EditOp> = Vec::new();
        let mut join_cursor_pos: Option<usize> = None;

        for &(start_line, end_line) in ranges.iter().rev() {
            let effective_end = if start_line == end_line {
                (start_line + 1).min(total_lines - 1)
            } else {
                end_line
            };
            if effective_end <= start_line {
                continue;
            }
            for line_idx in (start_line..effective_end).rev() {
                let line_a_start = self.rope.line_to_char(line_idx);
                let line_a_usable = self.line_len_chars(line_idx);
                let line_a_full = self.rope.line(line_idx).len_chars();
                let eol_start = line_a_start + line_a_usable;
                let line_b_start = line_a_start + line_a_full;
                let line_b_usable = self.line_len_chars(line_idx + 1);
                let line_b_str = self.line_str(line_idx + 1).unwrap_or_default();
                let b_leading_ws = line_b_str
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .count();
                let del_end = line_b_start + b_leading_ws.min(line_b_usable);

                let a_trimmed_end = {
                    let s = self.line_str(line_idx).unwrap_or_default();
                    let trailing = s
                        .chars()
                        .rev()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .count();
                    eol_start - trailing
                };

                let a_nonempty = a_trimmed_end > line_a_start;
                let b_nonempty = b_leading_ws < line_b_usable;
                let need_space = a_nonempty && b_nonempty;

                let del_op = EditOp {
                    pos_char: a_trimmed_end,
                    text: self.rope.slice(a_trimmed_end..del_end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);

                if need_space {
                    let ins_op = EditOp {
                        pos_char: a_trimmed_end,
                        text: " ".to_string(),
                        is_insert: true,
                    };
                    self.apply_edit_op(&ins_op, true);
                    ops.push(ins_op);
                }
                join_cursor_pos = Some(a_trimmed_end);
            }
        }

        if ops.is_empty() {
            return false;
        }
        let cursor_pos = join_cursor_pos.unwrap_or(self.cursor_char);
        self.commit_single(cursor_pos, None);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn sort_lines(&mut self, ascending: bool) -> bool {
        let total_lines = self.len_lines();
        if total_lines <= 1 {
            return false;
        }
        let primary = self.primary_selection();
        let (start_line, end_line) = if !primary.is_empty() {
            let (s, e) = self.selection_line_range(primary);
            if s < e {
                (s, e)
            } else {
                self.whole_doc_sort_range()
            }
        } else {
            self.whole_doc_sort_range()
        };
        if start_line >= end_line {
            return false;
        }

        let mut lines: Vec<String> = (start_line..=end_line)
            .map(|i| self.line_str(i).unwrap_or_default())
            .collect();
        let original = lines.clone();
        lines.sort();
        if !ascending {
            lines.reverse();
        }
        if lines == original {
            return false;
        }

        let eols: Vec<String> = (start_line..=end_line)
            .map(|i| self.line_ending_str_at(i))
            .collect();
        let default_eol = self.effective_eol_str().to_string();
        let mut replacement = String::new();
        for i in 0..lines.len() {
            replacement.push_str(&lines[i]);
            if i + 1 < lines.len() {
                if !eols[i].is_empty() {
                    replacement.push_str(&eols[i]);
                } else {
                    replacement.push_str(&default_eol);
                }
            } else if !eols[i].is_empty() {
                replacement.push_str(&eols[i]);
            }
        }

        let range_start = self.rope.line_to_char(start_line);
        let range_end = self.rope.line_to_char(end_line) + self.rope.line(end_line).len_chars();
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let old_text = self.rope.slice(range_start..range_end).to_string();
        let mut ops = Vec::with_capacity(2);
        let del_op = EditOp {
            pos_char: range_start,
            text: old_text,
            is_insert: false,
        };
        self.apply_edit_op(&del_op, false);
        ops.push(del_op);
        let ins_op = EditOp {
            pos_char: range_start,
            text: replacement,
            is_insert: true,
        };
        self.apply_edit_op(&ins_op, true);
        ops.push(ins_op);
        self.commit_single(range_start, None);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    fn whole_doc_sort_range(&self) -> (usize, usize) {
        let total = self.len_lines();
        if total <= 1 {
            return (0, 0);
        }
        let last = total - 1;
        if self.line_len_chars(last) == 0 && !self.line_ending_str_at(last - 1).is_empty() {
            (0, last - 1)
        } else {
            (0, last)
        }
    }

    pub fn transform_case(&mut self, transform: CaseTransform) -> bool {
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut targets: Vec<(usize, usize, bool, bool)> = Vec::with_capacity(before_sels.len());
        for (idx, sel) in before_sels.iter().enumerate() {
            let is_primary = idx == before_primary;
            if !sel.is_empty() {
                let (s, e) = sel.range();
                targets.push((s, e, true, is_primary));
            } else if let Some((s, e)) = self.word_range_for_head(sel.head) {
                targets.push((s, e, false, is_primary));
            }
        }
        if targets.is_empty() {
            return false;
        }
        targets.sort_by_key(|&(s, e, _, _)| (s, e));
        // Deduplicate overlapping targets.
        let mut deduped: Vec<(usize, usize, bool, bool)> = Vec::with_capacity(targets.len());
        for item in targets {
            if let Some(last) = deduped.last_mut()
                && item.0 < last.1
            {
                last.1 = last.1.max(item.1);
                last.2 |= item.2;
                last.3 |= item.3;
                continue;
            }
            deduped.push(item);
        }

        let mut ops: Vec<EditOp> = Vec::new();
        let mut replacements: Vec<(usize, usize, String, bool, bool)> =
            Vec::with_capacity(deduped.len());
        for &(s, e, was_sel, is_primary) in &deduped {
            let orig = self.rope.slice(s..e).to_string();
            let transformed = apply_case_transform(&orig, transform);
            if transformed != orig {
                replacements.push((s, e, transformed, was_sel, is_primary));
            }
        }
        if replacements.is_empty() {
            return false;
        }

        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> =
            Vec::with_capacity(replacements.len());
        for (s, e, text, was_sel, is_primary) in &replacements {
            let adj_s = ((*s as isize) + delta).max(0) as usize;
            let ins_chars = text.chars().count();
            delta += ins_chars as isize - (*e - *s) as isize;
            let sel = if *was_sel {
                Selection::new(adj_s, adj_s + ins_chars)
            } else {
                Selection::caret(adj_s + ins_chars)
            };
            new_items.push((sel, None, *is_primary));
        }

        for (s, e, text, _, _) in replacements.iter().rev() {
            let old_text = self.rope.slice(*s..*e).to_string();
            let del_op = EditOp {
                pos_char: *s,
                text: old_text,
                is_insert: false,
            };
            self.apply_edit_op(&del_op, false);
            ops.push(del_op);
            if !text.is_empty() {
                let ins_op = EditOp {
                    pos_char: *s,
                    text: text.clone(),
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }

        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn indent_lines(&mut self, tab_size: usize, insert_spaces: bool) -> bool {
        let indent_unit = if insert_spaces {
            " ".repeat(tab_size.clamp(1, 16))
        } else {
            "\t".to_string()
        };
        let unit_chars = indent_unit.chars().count();
        let ranges = self.merged_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let single_empty_line = ranges.len() == 1 && ranges[0].0 == ranges[0].1;

        let mut ops: Vec<EditOp> = Vec::new();
        for &(start_line, end_line) in ranges.iter().rev() {
            for line_idx in (start_line..=end_line).rev() {
                if !single_empty_line && self.line_len_chars(line_idx) == 0 {
                    continue;
                }
                let pos_char = self.rope.line_to_char(line_idx);
                let ins_op = EditOp {
                    pos_char,
                    text: indent_unit.clone(),
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }
        if ops.is_empty() {
            return false;
        }
        let _ = unit_chars;
        let items = self.adjust_selections_after_line_ops(&before_sels, before_primary, &ops);
        self.commit_items(items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn dedent_lines(&mut self, tab_size: usize) -> bool {
        let tab_size = tab_size.clamp(1, 16);
        let ranges = self.merged_line_ranges();
        if ranges.is_empty() {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut ops: Vec<EditOp> = Vec::new();

        for &(start_line, end_line) in ranges.iter().rev() {
            for line_idx in (start_line..=end_line).rev() {
                let line = self.line_str(line_idx).unwrap_or_default();
                let remove_chars = if line.starts_with('\t') {
                    1
                } else {
                    line.chars()
                        .take(tab_size)
                        .take_while(|c| *c == ' ')
                        .count()
                };
                if remove_chars == 0 {
                    continue;
                }
                let pos_char = self.rope.line_to_char(line_idx);
                let del_op = EditOp {
                    pos_char,
                    text: self
                        .rope
                        .slice(pos_char..pos_char + remove_chars)
                        .to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
        }

        if ops.is_empty() {
            return false;
        }
        let items = self.adjust_selections_after_line_ops(&before_sels, before_primary, &ops);
        self.commit_items(items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn smart_newline(
        &mut self,
        tab_size: usize,
        insert_spaces: bool,
        auto_indent: bool,
    ) -> bool {
        let eol = self.effective_eol_str().to_string();
        if !auto_indent {
            self.insert_str(&eol);
            return true;
        }

        let indent_unit = if insert_spaces {
            " ".repeat(tab_size.clamp(1, 16))
        } else {
            "\t".to_string()
        };
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;

        struct NewlineSpec {
            start: usize,
            end: usize,
            insert_text: String,
            cursor_offset: usize,
            is_primary: bool,
        }

        let mut specs: Vec<NewlineSpec> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let (start, end) = sel.range();
                let line_idx = self.rope.char_to_line(start);
                let line_start = self.rope.line_to_char(line_idx);
                let line_text = self.line_str(line_idx).unwrap_or_default();
                let indent_len_before_cursor = line_text
                    .chars()
                    .take(start - line_start)
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect::<String>();

                let prefix_chars: Vec<char> = self.rope.slice(line_start..start).chars().collect();
                let last_non_ws = prefix_chars
                    .iter()
                    .rev()
                    .find(|&&c| c != ' ' && c != '\t')
                    .copied();

                let end_line = self.rope.char_to_line(end);
                let end_line_end = self.rope.line_to_char(end_line) + self.line_len_chars(end_line);
                let next_non_ws = if end < end_line_end {
                    self.rope
                        .slice(end..end_line_end)
                        .chars()
                        .find(|&c| c != ' ' && c != '\t')
                } else {
                    None
                };

                let is_open_delim = matches!(last_non_ws, Some('{') | Some('(') | Some('['))
                    || (last_non_ws == Some(':')
                        && matches!(self.language, Language::Python | Language::Yaml));

                let is_matching_pair = matches!(
                    (last_non_ws, next_non_ws),
                    (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))
                );

                let (insert_text, cursor_offset) = if is_matching_pair {
                    let first_line = format!("{eol}{indent_len_before_cursor}{indent_unit}");
                    let cursor_offset = first_line.chars().count();
                    let full = format!("{first_line}{eol}{indent_len_before_cursor}");
                    (full, cursor_offset)
                } else if is_open_delim {
                    let text = format!("{eol}{indent_len_before_cursor}{indent_unit}");
                    let cursor_offset = text.chars().count();
                    (text, cursor_offset)
                } else {
                    let text = format!("{eol}{indent_len_before_cursor}");
                    let cursor_offset = text.chars().count();
                    (text, cursor_offset)
                };

                NewlineSpec {
                    start,
                    end,
                    insert_text,
                    cursor_offset,
                    is_primary: idx == before_primary,
                }
            })
            .collect();

        specs.sort_by_key(|s| (s.start, s.end));
        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::with_capacity(specs.len());
        for spec in &specs {
            let adj_s = ((spec.start as isize) + delta).max(0) as usize;
            let ins_chars = spec.insert_text.chars().count();
            delta += ins_chars as isize - (spec.end - spec.start) as isize;
            new_items.push((
                Selection::caret(adj_s + spec.cursor_offset),
                None,
                spec.is_primary,
            ));
        }

        let mut ops = Vec::new();
        for spec in specs.iter().rev() {
            if spec.end > spec.start {
                let del_op = EditOp {
                    pos_char: spec.start,
                    text: self.rope.slice(spec.start..spec.end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
            let ins_op = EditOp {
                pos_char: spec.start,
                text: spec.insert_text.clone(),
                is_insert: true,
            };
            self.apply_edit_op(&ins_op, true);
            ops.push(ins_op);
        }

        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn insert_auto_pair(&mut self, open: char) -> bool {
        let Some(close) = matching_auto_pair_close(open) else {
            return false;
        };
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut specs: Vec<(usize, usize, usize, usize, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let (s, e) = sel.range();
                (s, e, sel.anchor, sel.head, idx == before_primary)
            })
            .collect();
        specs.sort_by_key(|&(s, e, ..)| (s, e));

        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::with_capacity(specs.len());
        for &(s, e, anchor, head, is_primary) in &specs {
            let adj_s = ((s as isize) + delta).max(0) as usize;
            if s == e {
                delta += 2;
                new_items.push((Selection::caret(adj_s + 1), None, is_primary));
            } else {
                let len = e - s;
                delta += 2;
                let (new_a, new_h) = if head >= anchor {
                    (adj_s + 1, adj_s + 1 + len)
                } else {
                    (adj_s + 1 + len, adj_s + 1)
                };
                new_items.push((Selection::new(new_a, new_h), None, is_primary));
            }
        }

        let mut ops = Vec::new();
        let open_s = open.to_string();
        let close_s = close.to_string();
        for &(s, e, ..) in specs.iter().rev() {
            let ins_close = EditOp {
                pos_char: e,
                text: close_s.clone(),
                is_insert: true,
            };
            self.apply_edit_op(&ins_close, true);
            ops.push(ins_close);

            let ins_open = EditOp {
                pos_char: s,
                text: open_s.clone(),
                is_insert: true,
            };
            self.apply_edit_op(&ins_open, true);
            ops.push(ins_open);
        }

        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn handle_closing_delimiter(&mut self, close: char) -> bool {
        if !is_auto_pair_closer(close) {
            return false;
        }
        let len = self.rope.len_chars();
        if self
            .selections
            .iter()
            .any(|s| !s.is_empty() || s.head >= len || self.rope.char(s.head) != close)
        {
            return false;
        }
        let items: Vec<(Selection, Option<usize>, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                (
                    Selection::caret(s.head + 1),
                    None,
                    idx == self.primary_index,
                )
            })
            .collect();
        self.commit_items(items);
        self.undo_history.break_coalesce();
        true
    }

    pub fn backspace_auto_pair(&mut self) -> bool {
        let len = self.rope.len_chars();
        let all_paired = self.selections.iter().all(|s| {
            s.is_empty()
                && s.head > 0
                && s.head < len
                && matching_auto_pair_close(self.rope.char(s.head - 1))
                    == Some(self.rope.char(s.head))
        });
        if !all_paired || self.selections.is_empty() {
            return false;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let ranges: Vec<(usize, usize, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, s)| (s.head - 1, s.head + 1, idx == before_primary))
            .collect();
        self.delete_char_ranges(ranges, before_sels, before_primary);
        true
    }

    fn commit_items_updating_last_undo(&mut self, items: Vec<(Selection, Option<usize>, bool)>) {
        self.commit_items(items);
        // Update selections_after of the transaction just pushed by replace_all_text_undoable.
        if let Some(mut tx) = self.undo_history.take_for_undo() {
            let new_sels = self.selections.clone();
            let new_primary = self.primary_index;
            let tx_cursor = new_sels.get(new_primary).map_or(0, |s| s.head);
            let tx_sel = new_sels
                .get(new_primary)
                .filter(|s| !s.is_empty())
                .map(|s| s.anchor);
            tx.selections_after = new_sels;
            tx.primary_after = new_primary;
            tx.cursor_after = tx_cursor;
            tx.selection_after = tx_sel;
            self.undo_history.finish_redo(tx);
        }
    }

    pub fn find_matching_bracket(&self, char_pos: usize) -> Option<(usize, usize)> {
        find_matching_bracket(self, char_pos)
    }

    pub fn jump_to_matching_bracket(&mut self) -> bool {
        let Some((_, target)) = find_matching_bracket(self, self.cursor_char) else {
            return false;
        };
        self.commit_single(target, None);
        self.undo_history.break_coalesce();
        true
    }

    pub(crate) fn replace_spans_atomic(
        &mut self,
        mut replacements: Vec<(usize, usize, String)>,
        cursor_after_override: Option<usize>,
    ) -> usize {
        if replacements.is_empty() {
            return 0;
        }
        replacements.sort_by_key(|(s, e, _)| (*s, *e));
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let count = replacements.len();

        let mut ops = Vec::with_capacity(count * 2);
        let mut last_end_after = 0usize;
        let mut delta: isize = 0;
        for (s, e, text) in &replacements {
            let adj_s = ((*s as isize) + delta).max(0) as usize;
            let ins_chars = text.chars().count();
            delta += ins_chars as isize - (*e - *s) as isize;
            last_end_after = adj_s + ins_chars;
        }

        for (s, e, text) in replacements.iter().rev() {
            if *e > *s {
                let del_op = EditOp {
                    pos_char: *s,
                    text: self.rope.slice(*s..*e).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
            if !text.is_empty() {
                let ins_op = EditOp {
                    pos_char: *s,
                    text: text.clone(),
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }

        let target_cursor = cursor_after_override
            .unwrap_or(last_end_after)
            .min(self.rope.len_chars());
        self.commit_single(target_cursor, None);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        count
    }

    pub fn normalize_pasted_line_endings(s: &str) -> String {
        normalize_line_endings(s)
    }

    pub fn line_len_with_eol_chars(&self, line_idx: usize) -> usize {
        self.rope.get_line(line_idx).map_or(0, |s| s.len_chars())
    }
}

pub fn matching_auto_pair_close(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

pub fn is_auto_pair_closer(ch: char) -> bool {
    matches!(ch, ')' | ']' | '}' | '"' | '\'' | '`')
}

/// Finds the matching `()[]{}` bracket for the bracket at `char_pos` (or immediately before
/// `char_pos`). Respects strings and comments via tree-sitter when parsed.
/// Returns `Some((source_bracket_char_pos, matching_bracket_char_pos))`.
pub fn find_matching_bracket(doc: &Document, char_pos: usize) -> Option<(usize, usize)> {
    let rope = doc.rope();
    let len = rope.len_chars();
    if len == 0 {
        return None;
    }

    let probe = if char_pos < len && is_bracket_char(rope.char(char_pos)) {
        char_pos
    } else if char_pos > 0 && char_pos <= len && is_bracket_char(rope.char(char_pos - 1)) {
        char_pos - 1
    } else {
        return None;
    };

    if is_char_in_string_or_comment(doc, probe) {
        return None;
    }

    let ch = rope.char(probe);
    let (target, forward) = match ch {
        '(' => (')', true),
        '[' => (']', true),
        '{' => ('}', true),
        ')' => ('(', false),
        ']' => ('[', false),
        '}' => ('{', false),
        _ => return None,
    };

    let mut depth = 1usize;
    if forward {
        let mut idx = probe + 1;
        while idx < len {
            let c = rope.char(idx);
            if (c == ch || c == target) && !is_char_in_string_or_comment(doc, idx) {
                if c == ch {
                    depth += 1;
                } else {
                    depth -= 1;
                    if depth == 0 {
                        return Some((probe, idx));
                    }
                }
            }
            idx += 1;
        }
    } else {
        let mut idx = probe;
        while idx > 0 {
            idx -= 1;
            let c = rope.char(idx);
            if (c == ch || c == target) && !is_char_in_string_or_comment(doc, idx) {
                if c == ch {
                    depth += 1;
                } else {
                    depth -= 1;
                    if depth == 0 {
                        return Some((probe, idx));
                    }
                }
            }
        }
    }

    None
}

fn is_bracket_char(ch: char) -> bool {
    matches!(ch, '(' | ')' | '[' | ']' | '{' | '}')
}

fn is_char_in_string_or_comment(doc: &Document, char_pos: usize) -> bool {
    let Some(tree) = doc.tree() else {
        return false;
    };
    let rope = doc.rope();
    if char_pos >= rope.len_chars() {
        return false;
    }
    let byte_pos = rope.char_to_byte(char_pos);
    let Some(node) = tree
        .root_node()
        .descendant_for_byte_range(byte_pos, byte_pos)
    else {
        return false;
    };
    node_in_string_or_comment(node)
}

fn node_in_string_or_comment(mut node: Node<'_>) -> bool {
    loop {
        let kind = node.kind();
        if kind == "template_substitution"
            || kind == "interpolation"
            || kind == "string_interpolation"
            || kind == "embedded_template"
        {
            return false;
        }
        if kind.contains("comment")
            || kind.contains("string")
            || kind == "char_literal"
            || kind == "character"
            || kind == "heredoc_body"
        {
            return true;
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        node = parent;
    }
}

fn apply_case_transform(input: &str, transform: CaseTransform) -> String {
    match transform {
        CaseTransform::Uppercase => input.to_uppercase(),
        CaseTransform::Lowercase => input.to_lowercase(),
        CaseTransform::Titlecase => to_title_case(input),
        CaseTransform::SnakeCase => transform_per_line(input, to_snake_case),
        CaseTransform::CamelCase => transform_per_line(input, to_camel_case),
    }
}

fn transform_per_line(input: &str, f: fn(&str) -> String) -> String {
    if !input.contains('\n') && !input.contains('\r') {
        return f(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut start = 0usize;
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            out.push_str(&f(&input[start..i]));
            out.push_str("\r\n");
            i += 2;
            start = i;
        } else if bytes[i] == b'\n' || bytes[i] == b'\r' {
            out.push_str(&f(&input[start..i]));
            out.push(bytes[i] as char);
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start <= input.len() {
        out.push_str(&f(&input[start..]));
    }
    out
}

const COMBINING_MARK_RANGES: &[(u32, u32)] = &[
    (0x0300, 0x036F),
    (0x0483, 0x0489),
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DC),
    (0x06DF, 0x06E4),
    (0x06E7, 0x06E8),
    (0x06EA, 0x06ED),
    (0x0711, 0x0711),
    (0x0730, 0x074A),
    (0x07A6, 0x07B0),
    (0x07EB, 0x07F3),
    (0x07FD, 0x07FD),
    (0x0816, 0x0819),
    (0x081B, 0x0823),
    (0x0825, 0x0827),
    (0x0829, 0x082D),
    (0x0859, 0x085B),
    (0x0897, 0x089F),
    (0x08CA, 0x08E1),
    (0x08E3, 0x0903),
    (0x093A, 0x093C),
    (0x093E, 0x094F),
    (0x0951, 0x0957),
    (0x0962, 0x0963),
    (0x0981, 0x0983),
    (0x09BC, 0x09BC),
    (0x09BE, 0x09C4),
    (0x09C7, 0x09C8),
    (0x09CB, 0x09CD),
    (0x09D7, 0x09D7),
    (0x09E2, 0x09E3),
    (0x09FE, 0x09FE),
    (0x0A01, 0x0A03),
    (0x0A3C, 0x0A3C),
    (0x0A3E, 0x0A42),
    (0x0A47, 0x0A48),
    (0x0A4B, 0x0A4D),
    (0x0A51, 0x0A51),
    (0x0A70, 0x0A71),
    (0x0A75, 0x0A75),
    (0x0A81, 0x0A83),
    (0x0ABC, 0x0ABC),
    (0x0ABE, 0x0AC5),
    (0x0AC7, 0x0AC9),
    (0x0ACB, 0x0ACD),
    (0x0AE2, 0x0AE3),
    (0x0AFA, 0x0AFF),
    (0x0B01, 0x0B03),
    (0x0B3C, 0x0B3C),
    (0x0B3E, 0x0B44),
    (0x0B47, 0x0B48),
    (0x0B4B, 0x0B4D),
    (0x0B55, 0x0B57),
    (0x0B62, 0x0B63),
    (0x0B82, 0x0B82),
    (0x0BBE, 0x0BC2),
    (0x0BC6, 0x0BC8),
    (0x0BCA, 0x0BCD),
    (0x0BD7, 0x0BD7),
    (0x0C00, 0x0C04),
    (0x0C3C, 0x0C3C),
    (0x0C3E, 0x0C44),
    (0x0C46, 0x0C48),
    (0x0C4A, 0x0C4D),
    (0x0C55, 0x0C56),
    (0x0C62, 0x0C63),
    (0x0C81, 0x0C83),
    (0x0CBC, 0x0CBC),
    (0x0CBE, 0x0CC4),
    (0x0CC6, 0x0CC8),
    (0x0CCA, 0x0CCD),
    (0x0CD5, 0x0CD6),
    (0x0CE2, 0x0CE3),
    (0x0CF3, 0x0CF3),
    (0x0D00, 0x0D03),
    (0x0D3B, 0x0D3C),
    (0x0D3E, 0x0D44),
    (0x0D46, 0x0D48),
    (0x0D4A, 0x0D4D),
    (0x0D57, 0x0D57),
    (0x0D62, 0x0D63),
    (0x0D81, 0x0D83),
    (0x0DCA, 0x0DCA),
    (0x0DCF, 0x0DD4),
    (0x0DD6, 0x0DD6),
    (0x0DD8, 0x0DDF),
    (0x0DF2, 0x0DF3),
    (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC),
    (0x0EC8, 0x0ECE),
    (0x0F18, 0x0F19),
    (0x0F35, 0x0F35),
    (0x0F37, 0x0F37),
    (0x0F39, 0x0F39),
    (0x0F3E, 0x0F3F),
    (0x0F71, 0x0F84),
    (0x0F86, 0x0F87),
    (0x0F8D, 0x0F97),
    (0x0F99, 0x0FBC),
    (0x0FC6, 0x0FC6),
    (0x102B, 0x103E),
    (0x1056, 0x1059),
    (0x105E, 0x1060),
    (0x1062, 0x1064),
    (0x1067, 0x106D),
    (0x1071, 0x1074),
    (0x1082, 0x108D),
    (0x108F, 0x108F),
    (0x109A, 0x109D),
    (0x135D, 0x135F),
    (0x1712, 0x1715),
    (0x1732, 0x1734),
    (0x1752, 0x1753),
    (0x1772, 0x1773),
    (0x17B4, 0x17D3),
    (0x17DD, 0x17DD),
    (0x180B, 0x180D),
    (0x180F, 0x180F),
    (0x1885, 0x1886),
    (0x18A9, 0x18A9),
    (0x1920, 0x192B),
    (0x1930, 0x193B),
    (0x1A17, 0x1A1B),
    (0x1A55, 0x1A5E),
    (0x1A60, 0x1A7C),
    (0x1A7F, 0x1A7F),
    (0x1AB0, 0x1ADD),
    (0x1AE0, 0x1AEB),
    (0x1B00, 0x1B04),
    (0x1B34, 0x1B44),
    (0x1B6B, 0x1B73),
    (0x1B80, 0x1B82),
    (0x1BA1, 0x1BAD),
    (0x1BE6, 0x1BF3),
    (0x1C24, 0x1C37),
    (0x1CD0, 0x1CD2),
    (0x1CD4, 0x1CE8),
    (0x1CED, 0x1CED),
    (0x1CF4, 0x1CF4),
    (0x1CF7, 0x1CF9),
    (0x1DC0, 0x1DFF),
    (0x20D0, 0x20F0),
    (0x2CEF, 0x2CF1),
    (0x2D7F, 0x2D7F),
    (0x2DE0, 0x2DFF),
    (0x302A, 0x302F),
    (0x3099, 0x309A),
    (0xA66F, 0xA672),
    (0xA674, 0xA67D),
    (0xA69E, 0xA69F),
    (0xA6F0, 0xA6F1),
    (0xA802, 0xA802),
    (0xA806, 0xA806),
    (0xA80B, 0xA80B),
    (0xA823, 0xA827),
    (0xA82C, 0xA82C),
    (0xA880, 0xA881),
    (0xA8B4, 0xA8C5),
    (0xA8E0, 0xA8F1),
    (0xA8FF, 0xA8FF),
    (0xA926, 0xA92D),
    (0xA947, 0xA953),
    (0xA980, 0xA983),
    (0xA9B3, 0xA9C0),
    (0xA9E5, 0xA9E5),
    (0xAA29, 0xAA36),
    (0xAA43, 0xAA43),
    (0xAA4C, 0xAA4D),
    (0xAA7B, 0xAA7D),
    (0xAAB0, 0xAAB0),
    (0xAAB2, 0xAAB4),
    (0xAAB7, 0xAAB8),
    (0xAABE, 0xAABF),
    (0xAAC1, 0xAAC1),
    (0xAAEB, 0xAAEF),
    (0xAAF5, 0xAAF6),
    (0xABE3, 0xABEA),
    (0xABEC, 0xABED),
    (0xFB1E, 0xFB1E),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
    (0x101FD, 0x101FD),
    (0x102E0, 0x102E0),
    (0x10376, 0x1037A),
    (0x10A01, 0x10A03),
    (0x10A05, 0x10A06),
    (0x10A0C, 0x10A0F),
    (0x10A38, 0x10A3A),
    (0x10A3F, 0x10A3F),
    (0x10AE5, 0x10AE6),
    (0x10D24, 0x10D27),
    (0x10D69, 0x10D6D),
    (0x10EAB, 0x10EAC),
    (0x10EFA, 0x10EFF),
    (0x10F46, 0x10F50),
    (0x10F82, 0x10F85),
    (0x11000, 0x11002),
    (0x11038, 0x11046),
    (0x11070, 0x11070),
    (0x11073, 0x11074),
    (0x1107F, 0x11082),
    (0x110B0, 0x110BA),
    (0x110C2, 0x110C2),
    (0x11100, 0x11102),
    (0x11127, 0x11134),
    (0x11145, 0x11146),
    (0x11173, 0x11173),
    (0x11180, 0x11182),
    (0x111B3, 0x111C0),
    (0x111C9, 0x111CC),
    (0x111CE, 0x111CF),
    (0x1122C, 0x11237),
    (0x1123E, 0x1123E),
    (0x11241, 0x11241),
    (0x112DF, 0x112EA),
    (0x11300, 0x11303),
    (0x1133B, 0x1133C),
    (0x1133E, 0x11344),
    (0x11347, 0x11348),
    (0x1134B, 0x1134D),
    (0x11357, 0x11357),
    (0x11362, 0x11363),
    (0x11366, 0x1136C),
    (0x11370, 0x11374),
    (0x113B8, 0x113C0),
    (0x113C2, 0x113C2),
    (0x113C5, 0x113C5),
    (0x113C7, 0x113CA),
    (0x113CC, 0x113D0),
    (0x113D2, 0x113D2),
    (0x113E1, 0x113E2),
    (0x11435, 0x11446),
    (0x1145E, 0x1145E),
    (0x114B0, 0x114C3),
    (0x115AF, 0x115B5),
    (0x115B8, 0x115C0),
    (0x115DC, 0x115DD),
    (0x11630, 0x11640),
    (0x116AB, 0x116B7),
    (0x1171D, 0x1172B),
    (0x1182C, 0x1183A),
    (0x11930, 0x11935),
    (0x11937, 0x11938),
    (0x1193B, 0x1193E),
    (0x11940, 0x11940),
    (0x11942, 0x11943),
    (0x119D1, 0x119D7),
    (0x119DA, 0x119E0),
    (0x119E4, 0x119E4),
    (0x11A01, 0x11A0A),
    (0x11A33, 0x11A39),
    (0x11A3B, 0x11A3E),
    (0x11A47, 0x11A47),
    (0x11A51, 0x11A5B),
    (0x11A8A, 0x11A99),
    (0x11B60, 0x11B67),
    (0x11C2F, 0x11C36),
    (0x11C38, 0x11C3F),
    (0x11C92, 0x11CA7),
    (0x11CA9, 0x11CB6),
    (0x11D31, 0x11D36),
    (0x11D3A, 0x11D3A),
    (0x11D3C, 0x11D3D),
    (0x11D3F, 0x11D45),
    (0x11D47, 0x11D47),
    (0x11D8A, 0x11D8E),
    (0x11D90, 0x11D91),
    (0x11D93, 0x11D97),
    (0x11EF3, 0x11EF6),
    (0x11F00, 0x11F01),
    (0x11F03, 0x11F03),
    (0x11F34, 0x11F3A),
    (0x11F3E, 0x11F42),
    (0x11F5A, 0x11F5A),
    (0x13440, 0x13440),
    (0x13447, 0x13455),
    (0x1611E, 0x1612F),
    (0x16AF0, 0x16AF4),
    (0x16B30, 0x16B36),
    (0x16F4F, 0x16F4F),
    (0x16F51, 0x16F87),
    (0x16F8F, 0x16F92),
    (0x16FE4, 0x16FE4),
    (0x16FF0, 0x16FF1),
    (0x1BC9D, 0x1BC9E),
    (0x1CF00, 0x1CF2D),
    (0x1CF30, 0x1CF46),
    (0x1D165, 0x1D169),
    (0x1D16D, 0x1D172),
    (0x1D17B, 0x1D182),
    (0x1D185, 0x1D18B),
    (0x1D1AA, 0x1D1AD),
    (0x1D242, 0x1D244),
    (0x1DA00, 0x1DA36),
    (0x1DA3B, 0x1DA6C),
    (0x1DA75, 0x1DA75),
    (0x1DA84, 0x1DA84),
    (0x1DA9B, 0x1DA9F),
    (0x1DAA1, 0x1DAAF),
    (0x1E000, 0x1E006),
    (0x1E008, 0x1E018),
    (0x1E01B, 0x1E021),
    (0x1E023, 0x1E024),
    (0x1E026, 0x1E02A),
    (0x1E08F, 0x1E08F),
    (0x1E130, 0x1E136),
    (0x1E2AE, 0x1E2AE),
    (0x1E2EC, 0x1E2EF),
    (0x1E4EC, 0x1E4EF),
    (0x1E5EE, 0x1E5EF),
    (0x1E6E3, 0x1E6E3),
    (0x1E6E6, 0x1E6E6),
    (0x1E6EE, 0x1E6EF),
    (0x1E6F5, 0x1E6F5),
    (0x1E8D0, 0x1E8D6),
    (0x1E944, 0x1E94A),
    (0xE0100, 0xE01EF),
];

fn is_combining_mark(ch: char) -> bool {
    if ch.is_ascii() {
        return false;
    }
    let cp = ch as u32;
    COMBINING_MARK_RANGES
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn is_case_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || is_combining_mark(ch)
}

fn to_title_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut at_word_start = true;
    for ch in input.chars() {
        if is_combining_mark(ch) {
            if !at_word_start {
                for low in ch.to_lowercase() {
                    out.push(low);
                }
            } else {
                out.push(ch);
            }
        } else if ch.is_alphanumeric() {
            if at_word_start {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                at_word_start = false;
            } else {
                for low in ch.to_lowercase() {
                    out.push(low);
                }
            }
        } else {
            out.push(ch);
            at_word_start = true;
        }
    }
    out
}

fn split_identifier_words(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    for i in 0..chars.len() {
        let ch = chars[i];
        if is_combining_mark(ch) {
            if !current.is_empty() {
                current.push(ch);
            }
            continue;
        }
        if !ch.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }
        let prev = chars[..i]
            .iter()
            .rev()
            .copied()
            .find(|c| !is_combining_mark(*c));
        let next = chars[i + 1..]
            .iter()
            .copied()
            .find(|c| !is_combining_mark(*c));
        let is_camel_split = match prev {
            Some(p) if p.is_lowercase() && ch.is_uppercase() => true,
            Some(p) if p.is_ascii_digit() && ch.is_alphabetic() => true,
            Some(p)
                if p.is_uppercase()
                    && ch.is_uppercase()
                    && next.is_some_and(|n| n.is_lowercase()) =>
            {
                true
            }
            _ => false,
        };
        if is_camel_split && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn to_snake_case(input: &str) -> String {
    let words = split_identifier_words(input);
    if words.is_empty() {
        return input.to_string();
    }
    let lead: String = input
        .chars()
        .take_while(|c| !c.is_alphanumeric() && *c != '_' && *c != '-')
        .collect();
    let trail: String = input
        .chars()
        .rev()
        .take_while(|c| !is_case_word_char(*c) && *c != '_' && *c != '-')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let body = words
        .into_iter()
        .map(|w| w.to_lowercase())
        .collect::<Vec<_>>()
        .join("_");
    format!("{lead}{body}{trail}")
}

fn to_camel_case(input: &str) -> String {
    let words = split_identifier_words(input);
    if words.is_empty() {
        return input.to_string();
    }
    let lead: String = input
        .chars()
        .take_while(|c| !c.is_alphanumeric() && *c != '_' && *c != '-')
        .collect();
    let trail: String = input
        .chars()
        .rev()
        .take_while(|c| !is_case_word_char(*c) && *c != '_' && *c != '-')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let mut body = String::new();
    for (idx, word) in words.into_iter().enumerate() {
        let lower = word.to_lowercase();
        if idx == 0 {
            body.push_str(&lower);
        } else {
            let mut chars = lower.chars();
            if let Some(first) = chars.next() {
                for up in first.to_uppercase() {
                    body.push(up);
                }
                body.push_str(chars.as_str());
            }
        }
    }
    format!("{lead}{body}{trail}")
}

fn char_idx_to_byte(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}
