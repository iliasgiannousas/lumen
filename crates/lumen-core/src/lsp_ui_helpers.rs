use std::fs::File;
use std::io::{BufRead, BufReader};
use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoverSpan {
    Plain(String),
    Bold(String),
    InlineCode(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoverBlock {
    CodeBlock { lang: Option<String>, code: String },
    Paragraph(Vec<HoverSpan>),
    Divider,
}

#[derive(Default)]
struct SnippetState {
    final_cursor: Option<usize>,
    first_cursor: Option<usize>,
}

fn parse_snippet_seq(
    chars: &[char],
    idx: &mut usize,
    out: &mut String,
    state: &mut SnippetState,
    stop_at_brace: bool,
) {
    while *idx < chars.len() {
        let c = chars[*idx];
        if stop_at_brace && c == '}' {
            *idx += 1;
            return;
        }
        if c == '\\' && *idx + 1 < chars.len() {
            let next = chars[*idx + 1];
            if matches!(next, '$' | '}' | '\\') {
                out.push(next);
                *idx += 2;
            } else {
                out.push('\\');
                *idx += 1;
            }
            continue;
        }
        if c == '$' && *idx + 1 < chars.len() {
            let next = chars[*idx + 1];
            if next.is_ascii_digit() {
                let mut j = *idx + 1;
                let mut num = 0usize;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    num = num
                        .saturating_mul(10)
                        .saturating_add(chars[j].to_digit(10).unwrap_or(0) as usize);
                    j += 1;
                }
                let pos = out.chars().count();
                if num == 0 {
                    if state.final_cursor.is_none() {
                        state.final_cursor = Some(pos);
                    }
                } else if state.first_cursor.is_none() {
                    state.first_cursor = Some(pos);
                }
                *idx = j;
                continue;
            }
            if next == '{' {
                let mut j = *idx + 2;
                let mut num = 0usize;
                let mut has_num = false;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    has_num = true;
                    num = num
                        .saturating_mul(10)
                        .saturating_add(chars[j].to_digit(10).unwrap_or(0) as usize);
                    j += 1;
                }
                if j < chars.len() && chars[j] == ':' {
                    *idx = j + 1;
                    let mut inner = SnippetState::default();
                    parse_snippet_seq(chars, idx, out, &mut inner, true);
                    if state.final_cursor.is_none() {
                        state.final_cursor = inner.final_cursor;
                    }
                    if has_num {
                        let after = out.chars().count();
                        if num == 0 {
                            if state.final_cursor.is_none() {
                                state.final_cursor = Some(after);
                            }
                        } else if state.first_cursor.is_none() {
                            state.first_cursor = Some(after);
                        }
                    }
                    continue;
                }
                if j < chars.len() && chars[j] == '}' {
                    if has_num {
                        let pos = out.chars().count();
                        if num == 0 {
                            if state.final_cursor.is_none() {
                                state.final_cursor = Some(pos);
                            }
                        } else if state.first_cursor.is_none() {
                            state.first_cursor = Some(pos);
                        }
                    }
                    *idx = j + 1;
                    continue;
                }
                // Unknown `${...}` construct: skip balanced braces safely.
                *idx = j;
                let mut depth = 1usize;
                while *idx < chars.len() && depth > 0 {
                    match chars[*idx] {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    *idx += 1;
                }
                continue;
            }
        }
        out.push(c);
        *idx += 1;
    }
}

/// Strips LSP snippet syntax (`$0`, `$1`, `${1:default}`, nested/default placeholders)
/// and unescapes `\$`, `\}`, `\\`. Returns the plain text and an optional cursor
/// offset in Unicode scalar (`char`) units relative to the insertion start.
pub fn strip_lsp_snippet(raw: &str) -> (String, Option<usize>) {
    let chars: Vec<char> = raw.chars().collect();
    let mut idx = 0usize;
    let mut out = String::with_capacity(raw.len());
    let mut state = SnippetState::default();
    parse_snippet_seq(&chars, &mut idx, &mut out, &mut state, false);
    (out, state.final_cursor.or(state.first_cursor))
}

fn parse_inline_markdown(input: &str) -> Vec<HoverSpan> {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut plain = String::new();
    let mut spans = Vec::new();
    fn push_span(spans: &mut Vec<HoverSpan>, span: HoverSpan) {
        if let HoverSpan::Plain(text) = &span
            && let Some(HoverSpan::Plain(prev)) = spans.last_mut()
        {
            prev.push_str(text);
            return;
        }
        spans.push(span);
    }
    let flush_plain = |plain: &mut String, spans: &mut Vec<HoverSpan>| {
        if !plain.is_empty() {
            push_span(spans, HoverSpan::Plain(std::mem::take(plain)));
        }
    };

    while i < len {
        // Inline code span: `code`
        if chars[i] == '`' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '`') {
                let end = i + 1 + rel_end;
                let code: String = chars[i + 1..end].iter().collect();
                flush_plain(&mut plain, &mut spans);
                spans.push(HoverSpan::InlineCode(code));
                i = end + 1;
                continue;
            }
        }
        // Bold: **text**
        if chars[i] == '*' && i + 1 < len && chars[i + 1] == '*' {
            if let Some(rel_end) = (i + 2..len.saturating_sub(1))
                .find(|&k| chars[k] == '*' && chars[k + 1] == '*')
            {
                let bold: String = chars[i + 2..rel_end].iter().collect();
                flush_plain(&mut plain, &mut spans);
                spans.push(HoverSpan::Bold(bold));
                i = rel_end + 2;
                continue;
            }
        }
        // Markdown link: [label](url) -> label
        if chars[i] == '['
            && let Some(rel_close) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let close = i + 1 + rel_close;
            if close + 1 < len
                && chars[close + 1] == '('
                && let Some(rel_paren) = chars[close + 2..].iter().position(|&c| c == ')')
            {
                let label: String = chars[i + 1..close].iter().collect();
                flush_plain(&mut plain, &mut spans);
                push_span(&mut spans, HoverSpan::Plain(label));
                i = close + 2 + rel_paren + 1;
                continue;
            }
        }
        plain.push(chars[i]);
        i += 1;
    }
    flush_plain(&mut plain, &mut spans);
    spans
}

fn is_fence_line(trimmed: &str) -> Option<(char, String)> {
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    if first != '`' && first != '~' {
        return None;
    }
    if trimmed.chars().take(3).filter(|&c| c == first).count() < 3 {
        return None;
    }
    let rest = trimmed.trim_start_matches(first).trim();
    let lang = rest.split_whitespace().next().map(str::to_string);
    Some((first, lang.unwrap_or_default()))
}

/// Lightweight Markdown parser for hover cards: fenced code blocks, paragraphs
/// with plain/bold/inline-code spans, links reduced to their label, and `---` dividers.
pub fn parse_hover_markdown(raw: &str) -> Vec<HoverBlock> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut blocks = Vec::new();
    let mut paragraph_lines: Vec<String> = Vec::new();
    let mut i = 0usize;

    let flush_paragraph = |lines: &mut Vec<String>, blocks: &mut Vec<HoverBlock>| {
        if lines.is_empty() {
            return;
        }
        let joined = lines.join("\n");
        lines.clear();
        let spans = parse_inline_markdown(&joined);
        if !spans.is_empty() {
            blocks.push(HoverBlock::Paragraph(spans));
        }
    };

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if let Some((fence_char, lang)) = is_fence_line(trimmed) {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if t.chars().take(3).filter(|&c| c == fence_char).count() >= 3
                    && t.trim_start_matches(fence_char).trim().is_empty()
                {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            let lang = if lang.is_empty() { None } else { Some(lang) };
            blocks.push(HoverBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }
        if trimmed == "---" {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            blocks.push(HoverBlock::Divider);
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            i += 1;
            continue;
        }
        paragraph_lines.push(line.to_string());
        i += 1;
    }
    flush_paragraph(&mut paragraph_lines, &mut blocks);
    blocks
}

fn char_len_to_byte_index(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

/// Builds a single-line UTF-8-safe preview (<= `max_chars` scalar values) and
/// the UTF-8 byte range of the matched span inside that preview.
pub fn make_line_preview(
    line: &str,
    match_char_start: usize,
    match_char_end: usize,
    max_chars: usize,
) -> (String, Range<usize>) {
    let chars: Vec<char> = line.chars().collect();
    let total = chars.len();
    let ms = match_char_start.min(total);
    let me = match_char_end.clamp(ms, total);
    if max_chars == 0 {
        return (String::new(), 0..0);
    }
    if total <= max_chars {
        let preview: String = chars.iter().collect();
        let start_byte = char_len_to_byte_index(&preview, ms);
        let end_byte = char_len_to_byte_index(&preview, me);
        return (preview, start_byte..end_byte);
    }
    if max_chars <= 3 {
        let end = max_chars.min(total);
        let preview: String = chars[..end].iter().collect();
        let start_byte = char_len_to_byte_index(&preview, ms.min(end));
        let end_byte = char_len_to_byte_index(&preview, me.min(end)).max(start_byte);
        return (preview, start_byte..end_byte);
    }

    let budget = max_chars.saturating_sub(6).max(1);
    let mut start = if ms > budget / 2 {
        ms.saturating_sub(budget / 2)
    } else {
        0
    };
    let mut end = (start + budget).min(total);
    if end < me {
        end = me.min(total);
        start = end.saturating_sub(budget);
    }
    let has_prefix = start > 0;
    let has_suffix = end < total;
    let mut preview = String::new();
    if has_prefix {
        preview.push_str("...");
    }
    let prefix_bytes = preview.len();
    for ch in &chars[start..end] {
        preview.push(*ch);
    }
    if has_suffix {
        preview.push_str("...");
    }
    let mut clamped_ms = ms.clamp(start, end);
    let mut clamped_me = me.clamp(start, end).max(clamped_ms);
    if preview.chars().count() > max_chars {
        let truncated: String = preview.chars().take(max_chars).collect();
        preview = truncated;
        clamped_ms = clamped_ms.min(end);
        clamped_me = clamped_me.min(end);
    }
    let start_byte = prefix_bytes
        + chars[start..clamped_ms.min(end)]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>();
    let end_byte = (prefix_bytes
        + chars[start..clamped_me.min(end)]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>())
    .min(preview.len());
    let start_byte = start_byte.min(preview.len());
    (preview, start_byte..end_byte.max(start_byte))
}

/// Reads a single line from a file with `BufReader`, truncating safely to `max_chars`.
pub fn read_line_preview(path: &Path, line_0based: usize, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let Ok(file) = File::open(path) else {
        return String::new();
    };
    let mut reader = BufReader::new(file);
    let mut buf = String::new();
    for idx in 0..=line_0based {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) => return String::new(),
            Ok(_) => {}
            Err(_) => return String::new(),
        }
        if idx < line_0based {
            continue;
        }
    }
    let line = buf.trim_end_matches(['\r', '\n']);
    make_line_preview(line, 0, 0, max_chars).0
}

/// Flattened document outline symbol used by the Symbol palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub name: String,
    pub container_name: String,
    pub kind_tag: String,
    pub kind_group: String,
    pub line: usize,
    pub utf16_col: u32,
    pub end_line: usize,
    pub end_utf16_col: u32,
    pub depth: usize,
}

impl Default for OutlineSymbol {
    fn default() -> Self {
        Self {
            name: String::new(),
            container_name: String::new(),
            kind_tag: "var".to_string(),
            kind_group: "variable".to_string(),
            line: 0,
            utf16_col: 0,
            end_line: 0,
            end_utf16_col: 0,
            depth: 0,
        }
    }
}

impl OutlineSymbol {
    pub fn breadcrumb(&self) -> String {
        if self.container_name.is_empty() {
            self.name.clone()
        } else {
            format!("{}::{}", self.container_name, self.name)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbolNode {
    pub symbol: OutlineSymbol,
    pub children: Vec<OutlineSymbolNode>,
}

impl OutlineSymbolNode {
    pub fn new(symbol: OutlineSymbol, children: Vec<OutlineSymbolNode>) -> Self {
        Self { symbol, children }
    }
}

fn push_outline_node(
    node: OutlineSymbolNode,
    parent_container: &str,
    depth: usize,
    out: &mut Vec<OutlineSymbol>,
) {
    let mut sym = node.symbol;
    sym.depth = depth;
    if sym.container_name.is_empty() {
        sym.container_name = parent_container.to_string();
    } else if !parent_container.is_empty() && !sym.container_name.starts_with(parent_container) {
        sym.container_name = format!("{parent_container}::{}", sym.container_name);
    }
    let next_container = if parent_container.is_empty() {
        sym.name.clone()
    } else {
        format!("{parent_container}::{}", sym.name)
    };
    out.push(sym);
    for child in node.children {
        push_outline_node(child, &next_container, depth + 1, out);
    }
}

/// Flattens nested outline symbols depth-first, preserving parent breadcrumbs.
pub fn flatten_outline_nodes(nodes: Vec<OutlineSymbolNode>) -> Vec<OutlineSymbol> {
    let mut out = Vec::new();
    for node in nodes {
        push_outline_node(node, "", 0, &mut out);
    }
    out
}

/// Alias for `flatten_outline_nodes`.
pub fn flatten_outline_symbols(nodes: Vec<OutlineSymbolNode>) -> Vec<OutlineSymbol> {
    flatten_outline_nodes(nodes)
}

/// Sorts outline symbols by source position then depth.
pub fn sort_outline_symbols(symbols: &mut [OutlineSymbol]) {
    symbols.sort_by_key(|s| (s.line, s.utf16_col, s.depth, s.name.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_placeholders_nested_and_escapes() {
        assert_eq!(strip_lsp_snippet("plain"), ("plain".to_string(), None));
        assert_eq!(
            strip_lsp_snippet("fn ${1:name}($0)"),
            ("fn name()".to_string(), Some(8))
        );
        assert_eq!(
            strip_lsp_snippet("$0hello"),
            ("hello".to_string(), Some(0))
        );
        assert_eq!(
            strip_lsp_snippet("foo$1bar"),
            ("foobar".to_string(), Some(3))
        );
        assert_eq!(
            strip_lsp_snippet("x = ${1:outer ${2:inner}};"),
            ("x = outer inner;".to_string(), Some(15))
        );
        assert_eq!(
            strip_lsp_snippet(r"cost \$5 \} \\ done $0!"),
            (r"cost $5 } \ done !".to_string(), Some(17))
        );
        // $0 wins over earlier placeholders.
        assert_eq!(
            strip_lsp_snippet("${1:first} and $0"),
            ("first and ".to_string(), Some(10))
        );
        // Unclosed placeholder stays safe.
        let (text, cursor) = strip_lsp_snippet("prefix ${1:missing");
        assert_eq!(text, "prefix missing");
        assert!(cursor.is_some());
    }

    #[test]
    fn hover_markdown_blocks_fences_inline_bold_links_and_divider() {
        let md = "**bold** and `code` plus [link](https://example.com)\n\n```rust\nfn main() {}\n```\n---\nplain";
        let blocks = parse_hover_markdown(md);
        assert_eq!(blocks.len(), 4);
        match &blocks[0] {
            HoverBlock::Paragraph(spans) => {
                assert_eq!(
                    spans,
                    &vec![
                        HoverSpan::Bold("bold".to_string()),
                        HoverSpan::Plain(" and ".to_string()),
                        HoverSpan::InlineCode("code".to_string()),
                        HoverSpan::Plain(" plus link".to_string()),
                    ]
                );
            }
            other => panic!("expected paragraph, got {other:?}"),
        }
        assert_eq!(
            blocks[1],
            HoverBlock::CodeBlock {
                lang: Some("rust".to_string()),
                code: "fn main() {}".to_string()
            }
        );
        assert_eq!(blocks[2], HoverBlock::Divider);
        assert_eq!(
            blocks[3],
            HoverBlock::Paragraph(vec![HoverSpan::Plain("plain".to_string())])
        );

        // Fence without language.
        let blocks = parse_hover_markdown("```\ncode\n```");
        assert_eq!(
            blocks,
            vec![HoverBlock::CodeBlock {
                lang: None,
                code: "code".to_string()
            }]
        );
    }
    #[test]
    fn preview_helpers_bound_chars_and_preserve_utf8_boundaries() {
        let long = "αβγδεζηθικλμνξοπρστυφχψω emoji 🦀🦀🦀 tail";
        let (preview, range) = make_line_preview(long, 2, 4, 16);
        assert!(preview.chars().count() <= 16);
        assert!(preview.is_char_boundary(range.start));
        assert!(preview.is_char_boundary(range.end));
        assert!(range.start <= range.end);

        let dir = std::env::temp_dir().join(format!("lumen_preview_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.txt");
        std::fs::write(&path, "first line\nsecond 🦀 line αβγδεζηθικλμν\n").unwrap();
        assert_eq!(read_line_preview(&path, 0, 50), "first line");
        assert!(read_line_preview(&path, 1, 10).chars().count() <= 10);
        assert_eq!(read_line_preview(&path, 99, 10), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn outline_flatten_sort_and_breadcrumbs() {
        let parent = OutlineSymbol {
            name: "Type".to_string(),
            line: 1,
            utf16_col: 4,
            ..Default::default()
        };
        let child = OutlineSymbol {
            name: "method".to_string(),
            line: 3,
            utf16_col: 8,
            kind_tag: "mt".to_string(),
            ..Default::default()
        };
        let sibling = OutlineSymbol {
            name: "alpha".to_string(),
            line: 2,
            utf16_col: 0,
            ..Default::default()
        };
        let flat = flatten_outline_nodes(vec![
            OutlineSymbolNode::new(parent, vec![OutlineSymbolNode::new(child, vec![])]),
            OutlineSymbolNode::new(sibling, vec![]),
        ]);
        assert_eq!(flat.len(), 3);
        assert_eq!(flat[0].name, "Type");
        assert_eq!(flat[1].container_name, "Type");
        assert_eq!(flat[1].breadcrumb(), "Type::method");
        assert_eq!(flat[1].depth, 1);
        let mut sorted = flat;
        sort_outline_symbols(&mut sorted);
        assert_eq!(sorted[0].name, "Type");
        assert_eq!(sorted[1].name, "alpha");
        assert_eq!(sorted[2].name, "method");
    }

}
