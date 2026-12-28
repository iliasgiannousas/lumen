use std::ops::Range;

use crate::HighlightKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InlayHintKind {
    Type,
    Parameter,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHintItem {
    pub line: usize,
    pub col_utf16: u32,
    pub label: String,
    pub kind: InlayHintKind,
    pub padding_left: bool,
    pub padding_right: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentHighlightKind {
    Text,
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentHighlightItem {
    pub start_line: usize,
    pub start_utf16: u32,
    pub end_line: usize,
    pub end_utf16: u32,
    pub kind: DocumentHighlightKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticTokenSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub kind: HighlightKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SemanticTokenLegend {
    pub token_types: Vec<String>,
    pub token_modifiers: Vec<String>,
}

impl SemanticTokenLegend {
    pub fn has_modifier(&self, modifiers_bitset: u32, modifier_name: &str) -> bool {
        if modifiers_bitset == 0 {
            return false;
        }
        for (idx, name) in self.token_modifiers.iter().enumerate() {
            if idx >= 32 {
                break;
            }
            if (modifiers_bitset & (1u32 << idx)) != 0 && name == modifier_name {
                return true;
            }
        }
        false
    }

    pub fn map_highlight_kind(
        &self,
        token_type_idx: u32,
        modifiers_bitset: u32,
    ) -> Option<HighlightKind> {
        let token_type = self.token_types.get(token_type_idx as usize)?.as_str();
        let is_constant = self.has_modifier(modifiers_bitset, "constant");
        match token_type {
            "keyword" | "modifier" | "selfKeyword" | "lifetime" | "label" | "decorator"
            | "attribute" => Some(HighlightKind::Keyword),
            "string" | "regexp" => Some(HighlightKind::String),
            "comment" => Some(HighlightKind::Comment),
            "function" | "method" | "macro" => Some(HighlightKind::Function),
            "type" | "class" | "struct" | "enum" | "interface" | "typeParameter" | "namespace"
            | "module" | "builtinType" | "typeAlias" | "trait" | "union" | "derive" | "generic" => {
                Some(HighlightKind::Type)
            }
            "number" | "enumMember" | "boolean" | "constParameter" => {
                Some(HighlightKind::NumberConstant)
            }
            "operator" | "punctuation" | "formatSpecifier" => Some(HighlightKind::Punctuation),
            "variable" | "parameter" | "property" | "field" | "event" => {
                if is_constant {
                    Some(HighlightKind::NumberConstant)
                } else {
                    Some(HighlightKind::Variable)
                }
            }
            _ => None,
        }
    }
}

fn push_merged_span(
    out: &mut Vec<(Range<usize>, HighlightKind)>,
    range: Range<usize>,
    kind: HighlightKind,
) {
    if range.start >= range.end {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.1 == kind
        && last.0.end == range.start
    {
        last.0.end = range.end;
    } else {
        out.push((range, kind));
    }
}

/// Overlays `semantic_spans` on top of sorted, non-overlapping `base_spans` (from tree-sitter).
/// Any byte range covered by a semantic token span overrides the underlying base `HighlightKind`,
/// while uncovered portions retain their tree-sitter `HighlightKind`.
pub fn merge_semantic_tokens(
    base_spans: &[(Range<usize>, HighlightKind)],
    semantic_spans: &[SemanticTokenSpan],
) -> Vec<(Range<usize>, HighlightKind)> {
    if base_spans.is_empty() {
        return Vec::new();
    }
    if semantic_spans.is_empty() {
        return base_spans.to_vec();
    }

    let mut sem: Vec<SemanticTokenSpan> = semantic_spans
        .iter()
        .copied()
        .filter(|s| s.start_byte < s.end_byte)
        .collect();
    if sem.is_empty() {
        return base_spans.to_vec();
    }
    sem.sort_by_key(|s| (s.start_byte, s.end_byte));

    // Normalize overlapping semantic spans (later/narrower wins deterministically;
    // since LSP tokens are typically non-overlapping, keep non-overlapping slices).
    let mut out = Vec::with_capacity(base_spans.len() + sem.len());
    let mut sem_idx = 0usize;

    for (base_range, base_kind) in base_spans {
        let mut cursor = base_range.start;
        let base_end = base_range.end;
        if cursor >= base_end {
            continue;
        }
        while sem_idx < sem.len() && sem[sem_idx].end_byte <= cursor {
            sem_idx += 1;
        }

        let mut k = sem_idx;
        while k < sem.len() && sem[k].start_byte < base_end && cursor < base_end {
            let s = &sem[k];
            if s.end_byte <= cursor {
                k += 1;
                continue;
            }
            if s.start_byte > cursor {
                let gap_end = s.start_byte.min(base_end);
                push_merged_span(&mut out, cursor..gap_end, *base_kind);
                cursor = gap_end;
            }
            if cursor < base_end {
                let ov_start = cursor.max(s.start_byte);
                let ov_end = base_end.min(s.end_byte);
                if ov_start < ov_end {
                    push_merged_span(&mut out, ov_start..ov_end, s.kind);
                    cursor = ov_end;
                }
            }
            if s.end_byte <= cursor {
                k += 1;
            } else {
                break;
            }
        }
        if cursor < base_end {
            push_merged_span(&mut out, cursor..base_end, *base_kind);
        }
    }

    out
}

/// Overlays document-absolute `doc_semantic_spans` (assumed sorted by `start_byte`, or unsorted)
/// onto a single line's local-byte spans `0..line_len_bytes`.
pub fn merge_semantic_tokens_for_line(
    line_base: &[(Range<usize>, HighlightKind)],
    line_start_byte: usize,
    line_len_bytes: usize,
    doc_semantic_spans: &[SemanticTokenSpan],
) -> Vec<(Range<usize>, HighlightKind)> {
    if line_base.is_empty() || line_len_bytes == 0 || doc_semantic_spans.is_empty() {
        return line_base.to_vec();
    }
    let line_end_byte = line_start_byte.saturating_add(line_len_bytes);
    let mut local_spans = Vec::new();
    for span in doc_semantic_spans {
        if span.end_byte <= line_start_byte || span.start_byte >= line_end_byte {
            continue;
        }
        let s = span.start_byte.max(line_start_byte) - line_start_byte;
        let e = span.end_byte.min(line_end_byte) - line_start_byte;
        if s < e {
            local_spans.push(SemanticTokenSpan {
                start_byte: s,
                end_byte: e,
                kind: span.kind,
            });
        }
    }
    if local_spans.is_empty() {
        return line_base.to_vec();
    }
    merge_semantic_tokens(line_base, &local_spans)
}
