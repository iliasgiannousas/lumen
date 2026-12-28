use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::Document;
use crate::syntax::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FoldKind {
    Function,
    Type,
    Imports,
    Comment,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
    pub kind: FoldKind,
}

impl FoldRange {
    pub const fn new(start_line: usize, end_line: usize, kind: FoldKind) -> Self {
        Self {
            start_line,
            end_line,
            kind,
        }
    }

    pub const fn hidden_line_count(self) -> usize {
        self.end_line.saturating_sub(self.start_line)
    }
}

#[derive(Debug, Clone, Default)]
pub struct FoldState {
    ranges: Vec<FoldRange>,
    collapsed: BTreeSet<usize>,
}

impl FoldState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_ranges(&mut self, mut ranges: Vec<FoldRange>) {
        ranges.retain(|r| r.start_line < r.end_line);
        ranges.sort_by_key(|r| (r.start_line, std::cmp::Reverse(r.end_line), r.kind));
        // Keep at most one fold range per start_line (highest priority / largest).
        let mut deduped: Vec<FoldRange> = Vec::with_capacity(ranges.len());
        for r in ranges {
            if let Some(last) = deduped.last_mut()
                && last.start_line == r.start_line
            {
                if fold_priority(r.kind) < fold_priority(last.kind)
                    || (fold_priority(r.kind) == fold_priority(last.kind)
                        && r.end_line > last.end_line)
                {
                    *last = r;
                }
                continue;
            }
            deduped.push(r);
        }
        self.ranges = deduped;
        self.collapsed
            .retain(|start| self.ranges.iter().any(|r| r.start_line == *start));
    }

    pub fn ranges(&self) -> &[FoldRange] {
        &self.ranges
    }

    pub fn collapsed_lines(&self) -> &BTreeSet<usize> {
        &self.collapsed
    }

    pub fn is_collapsed(&self, start_line: usize) -> bool {
        self.collapsed.contains(&start_line)
    }

    pub fn range_starting_at(&self, start_line: usize) -> Option<FoldRange> {
        self.ranges
            .iter()
            .copied()
            .find(|r| r.start_line == start_line)
    }

    pub fn fold_at_line(&self, line: usize) -> Option<FoldRange> {
        if let Some(exact) = self.range_starting_at(line) {
            return Some(exact);
        }
        self.ranges
            .iter()
            .copied()
            .filter(|r| r.start_line <= line && line <= r.end_line)
            .min_by_key(|r| (r.end_line - r.start_line, std::cmp::Reverse(r.start_line)))
    }

    pub fn toggle_fold_at(&mut self, line: usize) -> bool {
        let Some(range) = self.fold_at_line(line) else {
            return false;
        };
        if !self.collapsed.remove(&range.start_line) {
            self.collapsed.insert(range.start_line);
        }
        true
    }

    pub fn fold(&mut self, start_line: usize) -> bool {
        if self.range_starting_at(start_line).is_none() {
            return false;
        }
        self.collapsed.insert(start_line)
    }

    pub fn unfold(&mut self, start_line: usize) -> bool {
        self.collapsed.remove(&start_line)
    }

    pub fn fold_all(&mut self) {
        for r in &self.ranges {
            self.collapsed.insert(r.start_line);
        }
    }

    pub fn unfold_all(&mut self) {
        self.collapsed.clear();
    }

    pub fn unfold_containing(&mut self, line: usize) -> bool {
        let to_unfold: Vec<usize> = self
            .ranges
            .iter()
            .filter(|r| {
                self.collapsed.contains(&r.start_line) && line > r.start_line && line <= r.end_line
            })
            .map(|r| r.start_line)
            .collect();
        if to_unfold.is_empty() {
            return false;
        }
        for start in to_unfold {
            self.collapsed.remove(&start);
        }
        true
    }

    pub fn is_line_hidden(&self, line: usize) -> bool {
        self.ranges.iter().any(|r| {
            self.collapsed.contains(&r.start_line) && line > r.start_line && line <= r.end_line
        })
    }

    pub fn visual_line_map(&self, total_doc_lines: usize) -> VisualLineMap {
        VisualLineMap::build(total_doc_lines, self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualLineMap {
    total_doc_lines: usize,
    visual_to_doc: Vec<usize>,
    doc_to_visual: Vec<Option<usize>>,
    doc_to_nearest_visual: Vec<usize>,
}

impl VisualLineMap {
    pub fn build(total_doc_lines: usize, fold_state: &FoldState) -> Self {
        let count = total_doc_lines.max(1);
        let mut hidden_until: usize = 0;
        let mut collapsed_ends: BTreeMap<usize, usize> = BTreeMap::new();
        for r in fold_state.ranges() {
            if fold_state.is_collapsed(r.start_line) && r.start_line < count {
                let clamped_end = r.end_line.min(count - 1);
                collapsed_ends
                    .entry(r.start_line)
                    .and_modify(|e| *e = (*e).max(clamped_end))
                    .or_insert(clamped_end);
            }
        }

        let mut visual_to_doc = Vec::with_capacity(count);
        let mut doc_to_visual = vec![None; count];
        let mut doc_to_nearest_visual = vec![0usize; count];

        let mut line = 0usize;
        while line < count {
            if line <= hidden_until && hidden_until > 0 && line > 0 {
                let nearest = visual_to_doc.len().saturating_sub(1);
                doc_to_nearest_visual[line] = nearest;
                line += 1;
                continue;
            }
            let vis = visual_to_doc.len();
            visual_to_doc.push(line);
            doc_to_visual[line] = Some(vis);
            doc_to_nearest_visual[line] = vis;

            if let Some(&end) = collapsed_ends.get(&line) {
                hidden_until = hidden_until.max(end);
            }
            line += 1;
        }

        Self {
            total_doc_lines: count,
            visual_to_doc,
            doc_to_visual,
            doc_to_nearest_visual,
        }
    }

    pub fn total_doc_lines(&self) -> usize {
        self.total_doc_lines
    }

    pub fn visual_line_count(&self) -> usize {
        self.visual_to_doc.len()
    }

    pub fn visual_to_doc(&self, visual_line: usize) -> Option<usize> {
        self.visual_to_doc.get(visual_line).copied()
    }

    pub fn doc_to_visual(&self, doc_line: usize) -> Option<usize> {
        self.doc_to_visual.get(doc_line).copied().flatten()
    }

    pub fn doc_to_nearest_visual(&self, doc_line: usize) -> Option<usize> {
        self.doc_to_nearest_visual.get(doc_line).copied()
    }

    pub fn is_hidden(&self, doc_line: usize) -> bool {
        doc_line < self.total_doc_lines && self.doc_to_visual[doc_line].is_none()
    }
}

pub fn compute_tree_sitter_folds(doc: &Document) -> Vec<FoldRange> {
    let total_lines = doc.len_lines();
    if total_lines <= 1 {
        return Vec::new();
    }
    let Some(tree) = doc.tree() else {
        return compute_brace_fallback_folds(doc);
    };

    let lang = doc.language();
    let mut ranges: Vec<FoldRange> = Vec::new();
    let mut import_spans: Vec<(usize, usize)> = Vec::new();
    let mut line_comment_spans: Vec<(usize, usize)> = Vec::new();

    collect_node_folds(
        tree.root_node(),
        lang,
        &mut ranges,
        &mut import_spans,
        &mut line_comment_spans,
    );

    // Group contiguous imports into FoldKind::Imports.
    group_contiguous_spans(&import_spans, doc, true, FoldKind::Imports, &mut ranges);
    // Group contiguous single-line comments into FoldKind::Comment.
    group_contiguous_spans(
        &line_comment_spans,
        doc,
        false,
        FoldKind::Comment,
        &mut ranges,
    );

    ranges.retain(|r| r.start_line < r.end_line && r.end_line < total_lines);
    ranges.sort_by_key(|r| (r.start_line, std::cmp::Reverse(r.end_line), r.kind));

    let mut deduped: Vec<FoldRange> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if let Some(last) = deduped.last_mut()
            && last.start_line == r.start_line
        {
            if fold_priority(r.kind) < fold_priority(last.kind)
                || (fold_priority(r.kind) == fold_priority(last.kind) && r.end_line > last.end_line)
            {
                *last = r;
            }
            continue;
        }
        deduped.push(r);
    }
    deduped
}

fn fold_priority(kind: FoldKind) -> u8 {
    match kind {
        FoldKind::Imports => 0,
        FoldKind::Function => 1,
        FoldKind::Type => 2,
        FoldKind::Comment => 3,
        FoldKind::Block => 4,
    }
}

fn node_line_span(node: Node<'_>) -> (usize, usize) {
    let start = node.start_position();
    let end = node.end_position();
    let end_line = if end.column == 0 && end.row > start.row {
        end.row - 1
    } else {
        end.row
    };
    (start.row, end_line)
}

fn collect_node_folds(
    node: Node<'_>,
    lang: Language,
    ranges: &mut Vec<FoldRange>,
    import_spans: &mut Vec<(usize, usize)>,
    line_comment_spans: &mut Vec<(usize, usize)>,
) {
    let kind = node.kind();
    let (start_line, end_line) = node_line_span(node);

    if is_import_node(kind, lang) {
        import_spans.push((start_line, end_line));
        // Still allow multi-line import statement itself to fold if standalone.
        if end_line > start_line {
            ranges.push(FoldRange::new(start_line, end_line, FoldKind::Imports));
        }
        return;
    }

    if is_comment_node(kind) {
        if end_line > start_line {
            ranges.push(FoldRange::new(start_line, end_line, FoldKind::Comment));
        } else {
            line_comment_spans.push((start_line, end_line));
        }
        return;
    }

    if end_line > start_line {
        if is_function_node(kind) {
            ranges.push(FoldRange::new(start_line, end_line, FoldKind::Function));
        } else if is_type_node(kind) {
            ranges.push(FoldRange::new(start_line, end_line, FoldKind::Type));
        } else if is_block_node(kind) {
            ranges.push(FoldRange::new(start_line, end_line, FoldKind::Block));
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_node_folds(child, lang, ranges, import_spans, line_comment_spans);
    }
}

fn group_contiguous_spans(
    spans: &[(usize, usize)],
    doc: &Document,
    allow_blank_gap: bool,
    kind: FoldKind,
    out: &mut Vec<FoldRange>,
) {
    if spans.is_empty() {
        return;
    }
    let mut sorted = spans.to_vec();
    sorted.sort_unstable();

    let mut group_start = sorted[0].0;
    let mut group_end = sorted[0].1;

    for &(s, e) in &sorted[1..] {
        let contiguous = if s <= group_end + 1 {
            true
        } else if allow_blank_gap {
            ((group_end + 1)..s).all(|l| doc.line_str(l).is_some_and(|line| line.trim().is_empty()))
        } else {
            false
        };
        if contiguous {
            group_end = group_end.max(e);
        } else {
            if group_end > group_start {
                out.push(FoldRange::new(group_start, group_end, kind));
            }
            group_start = s;
            group_end = e;
        }
    }
    if group_end > group_start {
        out.push(FoldRange::new(group_start, group_end, kind));
    }
}

fn is_import_node(kind: &str, lang: Language) -> bool {
    match lang {
        Language::Rust => matches!(kind, "use_declaration" | "extern_crate_declaration"),
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            matches!(kind, "import_statement")
        }
        Language::Python => matches!(kind, "import_statement" | "import_from_statement"),
        Language::Go => matches!(kind, "import_declaration"),
        Language::Java => matches!(kind, "import_declaration"),
        Language::CSharp => matches!(kind, "using_directive"),
        Language::C | Language::Cpp => matches!(kind, "preproc_include"),
        Language::Php => matches!(kind, "namespace_use_declaration"),
        _ => false,
    }
}

fn is_comment_node(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "html_comment"
    )
}

fn is_function_node(kind: &str) -> bool {
    matches!(
        kind,
        "function_item"
            | "function_definition"
            | "function_declaration"
            | "method_definition"
            | "method_declaration"
            | "constructor_declaration"
            | "arrow_function"
            | "function_expression"
            | "closure_expression"
            | "method"
            | "singleton_method"
            | "lambda_expression"
    )
}

fn is_type_node(kind: &str) -> bool {
    matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "trait_item"
            | "impl_item"
            | "mod_item"
            | "class_declaration"
            | "class_definition"
            | "interface_declaration"
            | "type_alias_declaration"
            | "type_declaration"
            | "type_spec"
            | "struct_specifier"
            | "enum_specifier"
            | "class_specifier"
            | "namespace_definition"
            | "module"
            | "class"
    )
}

fn is_block_node(kind: &str) -> bool {
    matches!(
        kind,
        "block"
            | "statement_block"
            | "compound_statement"
            | "declaration_list"
            | "field_declaration_list"
            | "enum_variant_list"
            | "match_block"
            | "if_statement"
            | "if_expression"
            | "for_statement"
            | "for_expression"
            | "while_statement"
            | "while_expression"
            | "loop_expression"
            | "object"
            | "array"
            | "table"
            | "table_array_element"
            | "block_mapping"
            | "block_sequence"
            | "element"
            | "rule_set"
            | "section"
    )
}

fn compute_brace_fallback_folds(doc: &Document) -> Vec<FoldRange> {
    let mut stack: Vec<usize> = Vec::new();
    let mut ranges: Vec<FoldRange> = Vec::new();
    for line_idx in 0..doc.len_lines() {
        let line = doc.line_str(line_idx).unwrap_or_default();
        for ch in line.chars() {
            if ch == '{' || ch == '[' {
                stack.push(line_idx);
            } else if (ch == '}' || ch == ']')
                && let Some(start_line) = stack.pop()
                && line_idx > start_line
            {
                ranges.push(FoldRange::new(start_line, line_idx, FoldKind::Block));
            }
        }
    }
    ranges.sort_by_key(|r| (r.start_line, std::cmp::Reverse(r.end_line)));
    ranges
}
