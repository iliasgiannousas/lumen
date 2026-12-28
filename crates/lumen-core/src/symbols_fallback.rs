use std::cmp::Reverse;

use ropey::Rope;
use tree_sitter::{Node, Point};

use crate::{Document, Language, OutlineSymbol, OutlineSymbolNode, flatten_outline_nodes};

const MAX_OUTLINE_DEPTH: usize = 48;
const MAX_OUTLINE_NODES: usize = 10_000;
const MAX_SYMBOL_NAME_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StickyScrollHeader {
    pub line: usize,
    pub end_line: usize,
    pub depth: usize,
    pub name: String,
    pub kind_tag: String,
    pub kind_group: String,
    pub display_text: String,
}

fn byte_col_to_utf16(rope: &Rope, line_idx: usize, byte_col: usize) -> u32 {
    if line_idx >= rope.len_lines() {
        return 0;
    }
    let line_slice = rope.line(line_idx);
    let clamped = byte_col.min(line_slice.len_bytes());
    let mut bytes_seen = 0usize;
    let mut utf16 = 0u32;
    for chunk in line_slice.chunks() {
        if bytes_seen >= clamped {
            break;
        }
        let take = (clamped - bytes_seen).min(chunk.len());
        let valid_len = floor_char_boundary(chunk, take);
        for ch in chunk[..valid_len].chars() {
            utf16 = utf16.saturating_add(ch.len_utf16() as u32);
        }
        bytes_seen += take;
        if valid_len < take {
            break;
        }
    }
    utf16
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn node_text_single_line(rope: &Rope, node: Node<'_>, max_chars: usize) -> String {
    let len_bytes = rope.len_bytes();
    let start = node.start_byte().min(len_bytes);
    let end = node.end_byte().min(len_bytes);
    if start >= end {
        return String::new();
    }
    let start_char = rope.byte_to_char(start);
    let end_char = rope.byte_to_char(end);
    let mut out = String::new();
    let mut prev_ws = false;
    for ch in rope.slice(start_char..end_char).chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

fn find_first_child_by_kind<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|&child| kinds.contains(&child.kind()))
}

fn extract_declarator_name(rope: &Rope, node: Node<'_>) -> String {
    if let Some(name_node) = node.child_by_field_name("name") {
        let name = node_text_single_line(rope, name_node, MAX_SYMBOL_NAME_CHARS);
        if !name.is_empty() {
            return name;
        }
    }
    if let Some(decl) = node.child_by_field_name("declarator") {
        return extract_declarator_name(rope, decl);
    }
    if let Some(ident) = find_first_child_by_kind(
        node,
        &[
            "identifier",
            "field_identifier",
            "qualified_identifier",
            "destructor_name",
            "operator_name",
        ],
    ) {
        return node_text_single_line(rope, ident, MAX_SYMBOL_NAME_CHARS);
    }
    node_text_single_line(rope, node, MAX_SYMBOL_NAME_CHARS)
}

fn make_symbol(
    rope: &Rope,
    name: String,
    kind_tag: &str,
    kind_group: &str,
    start: Point,
    end: Point,
) -> OutlineSymbol {
    let line = start.row;
    let end_line = end.row.max(line);
    let utf16_col = byte_col_to_utf16(rope, line, start.column);
    let end_utf16_col = byte_col_to_utf16(rope, end_line, end.column);
    OutlineSymbol {
        name,
        container_name: String::new(),
        kind_tag: kind_tag.to_string(),
        kind_group: kind_group.to_string(),
        line,
        utf16_col,
        end_line,
        end_utf16_col,
        depth: 0,
    }
}

fn classify_node(
    language: Language,
    rope: &Rope,
    node: Node<'_>,
) -> Option<(String, &'static str, &'static str)> {
    let kind = node.kind();
    match language {
        Language::Rust => match kind {
            "function_item" | "function_signature_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "fn", "function"))
            }
            "struct_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "st", "type"))
            }
            "enum_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "en", "type"))
            }
            "trait_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "if", "interface"))
            }
            "impl_item" => {
                let ty = node
                    .child_by_field_name("type")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                if ty.is_empty() {
                    return None;
                }
                let label = if let Some(tr) = node.child_by_field_name("trait") {
                    let tr_name = node_text_single_line(rope, tr, 60);
                    if tr_name.is_empty() {
                        format!("impl {ty}")
                    } else {
                        format!("impl {tr_name} for {ty}")
                    }
                } else {
                    format!("impl {ty}")
                };
                Some((label, "cl", "class"))
            }
            "mod_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "ns", "namespace"))
            }
            "type_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "ty", "type"))
            }
            "const_item" | "static_item" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "co", "constant"))
            }
            "macro_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((format!("{name}!"), "fn", "function"))
            }
            _ => None,
        },
        Language::Python => match kind {
            "function_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                let is_method = node
                    .parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|gp| gp.kind() == "class_definition");
                let (tag, group) = if is_method {
                    ("mt", "method")
                } else {
                    ("fn", "function")
                };
                (!name.is_empty()).then_some((name, tag, group))
            }
            "class_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "cl", "class"))
            }
            _ => None,
        },
        Language::JavaScript | Language::TypeScript | Language::Tsx => match kind {
            "function_declaration" | "generator_function_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "fn", "function"))
            }
            "method_definition" | "method_signature" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "mt", "method"))
            }
            "class_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "cl", "class"))
            }
            "interface_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "if", "interface"))
            }
            "type_alias_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "ty", "type"))
            }
            "enum_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "en", "type"))
            }
            "variable_declarator" => {
                let val_kind = node.child_by_field_name("value").map(|v| v.kind());
                if matches!(
                    val_kind,
                    Some(
                        "arrow_function"
                            | "function_expression"
                            | "function"
                            | "generator_function"
                    )
                ) {
                    let name = node
                        .child_by_field_name("name")
                        .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                        .unwrap_or_default();
                    (!name.is_empty()).then_some((name, "fn", "function"))
                } else {
                    None
                }
            }
            _ => None,
        },
        Language::Go => match kind {
            "function_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "fn", "function"))
            }
            "method_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "mt", "method"))
            }
            "type_spec" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                let ty_kind = node.child_by_field_name("type").map(|t| t.kind());
                let (tag, group) = match ty_kind {
                    Some("struct_type") => ("st", "type"),
                    Some("interface_type") => ("if", "interface"),
                    _ => ("ty", "type"),
                };
                (!name.is_empty()).then_some((name, tag, group))
            }
            _ => None,
        },
        Language::C | Language::Cpp => match kind {
            "function_definition" => {
                let name = extract_declarator_name(rope, node);
                (!name.is_empty()).then_some((name, "fn", "function"))
            }
            "struct_specifier" if node.child_by_field_name("body").is_some() => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "st", "type"))
            }
            "enum_specifier" if node.child_by_field_name("body").is_some() => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "en", "type"))
            }
            "class_specifier" if node.child_by_field_name("body").is_some() => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "cl", "class"))
            }
            "namespace_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_else(|| "(anonymous)".to_string());
                Some((name, "ns", "namespace"))
            }
            _ => None,
        },
        Language::Java | Language::CSharp => match kind {
            "class_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "cl", "class"))
            }
            "interface_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "if", "interface"))
            }
            "enum_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "en", "type"))
            }
            "struct_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "st", "type"))
            }
            "method_declaration" | "constructor_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "mt", "method"))
            }
            "namespace_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "ns", "namespace"))
            }
            _ => None,
        },
        Language::Ruby => match kind {
            "method" | "singleton_method" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "mt", "method"))
            }
            "class" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "cl", "class"))
            }
            "module" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "ns", "namespace"))
            }
            _ => None,
        },
        Language::Php => match kind {
            "function_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "fn", "function"))
            }
            "method_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "mt", "method"))
            }
            "class_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "cl", "class"))
            }
            "interface_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "if", "interface"))
            }
            "trait_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "st", "type"))
            }
            "enum_declaration" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "en", "type"))
            }
            "namespace_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "ns", "namespace"))
            }
            _ => None,
        },
        Language::Bash => match kind {
            "function_definition" => {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!name.is_empty()).then_some((name, "fn", "function"))
            }
            _ => None,
        },
        Language::Css => match kind {
            "rule_set" => {
                let sel = find_first_child_by_kind(node, &["selectors"])
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!sel.is_empty()).then_some((sel, "cl", "type"))
            }
            "media_statement" => {
                let text = node_text_single_line(rope, node, 60);
                let header = text.split('{').next().unwrap_or(&text).trim().to_string();
                (!header.is_empty()).then_some((header, "ns", "namespace"))
            }
            _ => None,
        },
        Language::Html => match kind {
            "element" => {
                let start_tag = find_first_child_by_kind(node, &["start_tag"])?;
                let tag_name = find_first_child_by_kind(start_tag, &["tag_name"])
                    .map(|n| node_text_single_line(rope, n, 40))
                    .unwrap_or_default();
                (!tag_name.is_empty()).then_some((tag_name, "st", "type"))
            }
            _ => None,
        },
        Language::Markdown => match kind {
            "atx_heading" | "setext_heading" => {
                let raw = node_text_single_line(rope, node, MAX_SYMBOL_NAME_CHARS);
                let trimmed = raw.trim_start_matches('#').trim().to_string();
                (!trimmed.is_empty()).then_some((trimmed, "ns", "namespace"))
            }
            _ => None,
        },
        Language::Toml => match kind {
            "table" | "table_array_element" => {
                let text = node_text_single_line(rope, node, 80);
                let header = text
                    .lines()
                    .next()
                    .unwrap_or(&text)
                    .trim_matches(|c| c == '[' || c == ']')
                    .trim()
                    .to_string();
                (!header.is_empty()).then_some((header, "ns", "namespace"))
            }
            "pair" => {
                let mut cursor = node.walk();
                let key = node
                    .named_children(&mut cursor)
                    .next()
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!key.is_empty()).then_some((key, "pr", "property"))
            }
            _ => None,
        },
        Language::Json => match kind {
            "pair" => {
                let key = node
                    .child_by_field_name("key")
                    .map(|n| {
                        node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS)
                            .trim_matches('"')
                            .to_string()
                    })
                    .unwrap_or_default();
                (!key.is_empty()).then_some((key, "pr", "property"))
            }
            _ => None,
        },
        Language::Yaml => match kind {
            "block_mapping_pair" => {
                let key = node
                    .child_by_field_name("key")
                    .map(|n| node_text_single_line(rope, n, MAX_SYMBOL_NAME_CHARS))
                    .unwrap_or_default();
                (!key.is_empty()).then_some((key, "pr", "property"))
            }
            _ => None,
        },
        Language::PlainText => None,
    }
}

fn collect_outline_children(
    language: Language,
    rope: &Rope,
    node: Node<'_>,
    depth: usize,
    visited: &mut usize,
    out: &mut Vec<OutlineSymbolNode>,
) {
    if depth >= MAX_OUTLINE_DEPTH || *visited >= MAX_OUTLINE_NODES {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if *visited >= MAX_OUTLINE_NODES {
            break;
        }
        *visited += 1;
        if let Some((name, tag, group)) = classify_node(language, rope, child) {
            let symbol = make_symbol(
                rope,
                name,
                tag,
                group,
                child.start_position(),
                child.end_position(),
            );
            let mut nested = Vec::new();
            collect_outline_children(language, rope, child, depth + 1, visited, &mut nested);
            out.push(OutlineSymbolNode::new(symbol, nested));
        } else {
            collect_outline_children(language, rope, child, depth + 1, visited, out);
        }
    }
}

/// Extracts a hierarchical outline tree directly from the document's tree-sitter AST.
/// Used as a deterministic fallback when no LSP server is running or supports document symbols.
pub fn extract_tree_sitter_outline_nodes(doc: &Document) -> Vec<OutlineSymbolNode> {
    let Some(tree) = doc.tree() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut visited = 0usize;
    collect_outline_children(
        doc.language(),
        doc.rope(),
        tree.root_node(),
        0,
        &mut visited,
        &mut out,
    );
    out
}

/// Extracts flattened `OutlineSymbol` entries from the document's tree-sitter AST,
/// preserving nesting depth and `container_name` breadcrumbs.
pub fn extract_tree_sitter_outline(doc: &Document) -> Vec<OutlineSymbol> {
    flatten_outline_nodes(extract_tree_sitter_outline_nodes(doc))
}

/// Returns the enclosing symbol chain (outermost to innermost) at `(line, utf16_col)`.
pub fn enclosing_symbols_at<'a>(
    symbols: &'a [OutlineSymbol],
    line: usize,
    utf16_col: u32,
) -> Vec<&'a OutlineSymbol> {
    let mut matches: Vec<&'a OutlineSymbol> = symbols
        .iter()
        .filter(|sym| {
            let after_start = line > sym.line || (line == sym.line && utf16_col >= sym.utf16_col);
            let before_end =
                line < sym.end_line || (line == sym.end_line && utf16_col <= sym.end_utf16_col);
            after_start && before_end
        })
        .collect();

    matches.sort_by_key(|sym| {
        (
            sym.depth,
            sym.line,
            sym.utf16_col,
            Reverse(sym.end_line),
            Reverse(sym.end_utf16_col),
        )
    });
    matches
}

/// Formats the enclosing symbol breadcrumb at `(line, utf16_col)` using
/// `OutlineSymbol::breadcrumb()`.
pub fn enclosing_breadcrumb(
    symbols: &[OutlineSymbol],
    line: usize,
    utf16_col: u32,
) -> Option<String> {
    let chain = enclosing_symbols_at(symbols, line, utf16_col);
    let innermost = chain.last()?;
    let formatted = innermost.breadcrumb();
    if formatted.is_empty() {
        None
    } else {
        Some(formatted)
    }
}

/// Resolves enclosing multi-line scope headers for Sticky Scroll when the viewport's
/// top visible line is `first_visible_line` (0-based), capped to `max_lines`.
pub fn sticky_scroll_headers(
    symbols: &[OutlineSymbol],
    first_visible_line: usize,
    max_lines: usize,
) -> Vec<StickyScrollHeader> {
    sticky_scroll_headers_impl(None, symbols, first_visible_line, max_lines)
}

/// Resolves Sticky Scroll headers and populates `display_text` with trimmed source
/// lines from `doc` when available.
pub fn sticky_scroll_headers_with_doc(
    doc: &Document,
    symbols: &[OutlineSymbol],
    first_visible_line: usize,
    max_lines: usize,
) -> Vec<StickyScrollHeader> {
    sticky_scroll_headers_impl(Some(doc), symbols, first_visible_line, max_lines)
}

fn sticky_scroll_headers_impl(
    doc: Option<&Document>,
    symbols: &[OutlineSymbol],
    first_visible_line: usize,
    max_lines: usize,
) -> Vec<StickyScrollHeader> {
    if max_lines == 0 || first_visible_line == 0 || symbols.is_empty() {
        return Vec::new();
    }
    let cap = max_lines.clamp(1, 10);

    let mut candidates: Vec<&OutlineSymbol> = symbols
        .iter()
        .filter(|sym| {
            sym.end_line > sym.line
                && sym.line < first_visible_line
                && sym.end_line > first_visible_line
        })
        .collect();

    candidates.sort_by_key(|sym| {
        (
            sym.depth,
            sym.line,
            sym.utf16_col,
            Reverse(sym.end_line),
            Reverse(sym.end_utf16_col),
        )
    });

    let mut out = Vec::new();
    for sym in candidates {
        if out
            .iter()
            .any(|existing: &StickyScrollHeader| existing.line == sym.line)
        {
            continue;
        }
        let display_text = doc
            .and_then(|d| d.line_str(sym.line))
            .map(|s| s.trim_end().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| sym.name.clone());

        out.push(StickyScrollHeader {
            line: sym.line,
            end_line: sym.end_line,
            depth: sym.depth,
            name: sym.name.clone(),
            kind_tag: sym.kind_tag.clone(),
            kind_group: sym.kind_group.clone(),
            display_text,
        });
        if out.len() >= cap {
            break;
        }
    }
    out
}
