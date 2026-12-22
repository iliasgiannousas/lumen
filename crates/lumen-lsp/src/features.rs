use std::collections::HashMap;
use std::path::PathBuf;

use lsp_types::{
    CodeActionOrCommand, CompletionItem, CompletionItemKind, CompletionResponse,
    CompletionTextEdit, DocumentChangeOperation, DocumentChanges, DocumentSymbol,
    DocumentSymbolResponse, Documentation, Hover, HoverContents, Location, MarkedString,
    MarkupContent, OneOf, PrepareRenameResponse, Range, ResourceOp, SymbolInformation, SymbolKind,
    TextDocumentEdit, TextEdit, WorkspaceEdit,
};

use lumen_core::{
    OutlineSymbol, OutlineSymbolNode, Utf16TextEdit, flatten_outline_nodes, sort_outline_symbols,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeDto {
    pub start_line: u32,
    pub start_character: u32,
    pub end_line: u32,
    pub end_character: u32,
}

impl From<Range> for RangeDto {
    fn from(range: Range) -> Self {
        Self {
            start_line: range.start.line,
            start_character: range.start.character,
            end_line: range.end.line,
            end_character: range.end.character,
        }
    }
}

impl RangeDto {
    pub fn start_utf16(&self) -> (u32, u32) {
        (self.start_line, self.start_character)
    }

    pub fn end_utf16(&self) -> (u32, u32) {
        (self.end_line, self.end_character)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionCandidate {
    pub label: String,
    pub filter_text: String,
    pub kind_tag: String,
    pub kind_group: String,
    pub detail: String,
    pub documentation_preview: String,
    pub insert_text: String,
    pub is_snippet: bool,
    pub text_edit_range: Option<RangeDto>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCompletion {
    pub items: Vec<CompletionCandidate>,
    pub is_incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverInfo {
    pub raw_markdown: String,
    pub range: Option<RangeDto>,
}

pub fn completion_kind_tag(kind: Option<CompletionItemKind>) -> (&'static str, &'static str) {
    let Some(kind) = kind else {
        return ("var", "variable");
    };
    if kind == CompletionItemKind::FUNCTION {
        ("fn", "function")
    } else if kind == CompletionItemKind::METHOD || kind == CompletionItemKind::CONSTRUCTOR {
        ("mt", "function")
    } else if kind == CompletionItemKind::STRUCT {
        ("st", "type")
    } else if kind == CompletionItemKind::ENUM {
        ("en", "type")
    } else if kind == CompletionItemKind::INTERFACE {
        ("if", "type")
    } else if kind == CompletionItemKind::CLASS || kind == CompletionItemKind::TYPE_PARAMETER {
        ("typ", "type")
    } else if kind == CompletionItemKind::KEYWORD || kind == CompletionItemKind::OPERATOR {
        ("kw", "keyword")
    } else if kind == CompletionItemKind::VARIABLE {
        ("var", "variable")
    } else if kind == CompletionItemKind::FIELD {
        ("fld", "variable")
    } else if kind == CompletionItemKind::PROPERTY {
        ("pr", "variable")
    } else if kind == CompletionItemKind::MODULE || kind == CompletionItemKind::FILE {
        ("mod", "module")
    } else if kind == CompletionItemKind::VALUE || kind == CompletionItemKind::ENUM_MEMBER {
        ("val", "module")
    } else if kind == CompletionItemKind::SNIPPET {
        ("sn", "snippet")
    } else if kind == CompletionItemKind::CONSTANT {
        ("cn", "constant")
    } else {
        ("var", "variable")
    }
}

fn documentation_preview(doc: Option<&Documentation>) -> String {
    let raw = match doc {
        Some(Documentation::String(s)) => s.clone(),
        Some(Documentation::MarkupContent(MarkupContent { value, .. })) => value.clone(),
        None => return String::new(),
    };
    const MAX_PREVIEW_CHARS: usize = 240;
    if raw.chars().count() <= MAX_PREVIEW_CHARS {
        return raw;
    }
    let mut preview: String = raw.chars().take(MAX_PREVIEW_CHARS).collect();
    preview.push('…');
    preview
}

fn normalize_completion_item(item: CompletionItem) -> CompletionCandidate {
    let label = item.label;
    let filter_text = item.filter_text.clone().unwrap_or_else(|| label.clone());
    let (kind_tag, kind_group) = completion_kind_tag(item.kind);
    let detail = item.detail.clone().unwrap_or_default();
    let documentation_preview = documentation_preview(item.documentation.as_ref());
    let is_snippet = item.insert_text_format == Some(lsp_types::InsertTextFormat::SNIPPET);

    let (insert_text, text_edit_range) = match item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => (edit.new_text, Some(RangeDto::from(edit.range))),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => {
            (edit.new_text, Some(RangeDto::from(edit.replace)))
        }
        None => (item.insert_text.unwrap_or_else(|| label.clone()), None),
    };

    CompletionCandidate {
        label,
        filter_text,
        kind_tag: kind_tag.to_string(),
        kind_group: kind_group.to_string(),
        detail,
        documentation_preview,
        insert_text,
        is_snippet,
        text_edit_range,
    }
}

/// Parses Cargo/LSP completion responses (`Array` and `List`) into bounded candidates,
/// prioritizing `sort_text` then `label`.
pub fn parse_completion_response(
    response: CompletionResponse,
    max_items: usize,
) -> ParsedCompletion {
    let (mut raw_items, is_incomplete) = match response {
        CompletionResponse::Array(items) => (items, false),
        CompletionResponse::List(list) => (list.items, list.is_incomplete),
    };
    raw_items.sort_by(|a, b| {
        let a_sort = a.sort_text.as_deref().unwrap_or(a.label.as_str());
        let b_sort = b.sort_text.as_deref().unwrap_or(b.label.as_str());
        a_sort.cmp(b_sort).then_with(|| a.label.cmp(&b.label))
    });
    if max_items < raw_items.len() {
        raw_items.truncate(max_items);
    }
    ParsedCompletion {
        items: raw_items
            .into_iter()
            .map(normalize_completion_item)
            .collect(),
        is_incomplete,
    }
}

pub fn parse_completion_response_value(
    value: serde_json::Value,
    max_items: usize,
) -> Option<ParsedCompletion> {
    if value.is_null() {
        return None;
    }
    let response: CompletionResponse = serde_json::from_value(value).ok()?;
    Some(parse_completion_response(response, max_items))
}

fn marked_string_to_markdown(marked: MarkedString) -> String {
    match marked {
        MarkedString::String(s) => s,
        MarkedString::LanguageString(ls) => {
            format!("```{}\n{}\n```", ls.language, ls.value)
        }
    }
}

pub fn hover_contents_to_markdown(contents: HoverContents) -> String {
    match contents {
        HoverContents::Scalar(marked) => marked_string_to_markdown(marked),
        HoverContents::Array(items) => items
            .into_iter()
            .map(marked_string_to_markdown)
            .collect::<Vec<_>>()
            .join("\n\n"),
        HoverContents::Markup(markup) => markup.value,
    }
}

pub fn parse_hover_response(hover: Hover) -> HoverInfo {
    HoverInfo {
        raw_markdown: hover_contents_to_markdown(hover.contents),
        range: hover.range.map(RangeDto::from),
    }
}

pub fn parse_hover_response_value(value: serde_json::Value) -> Option<HoverInfo> {
    if value.is_null() {
        return None;
    }
    let hover: Hover = serde_json::from_value(value).ok()?;
    Some(parse_hover_response(hover))
}

pub fn cancel_request_notification(id: u64) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "$/cancelRequest",
        "params": { "id": id },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceLocation {
    pub path: PathBuf,
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
}

/// Parses `textDocument/references` response: `null` -> empty, array -> locations.
pub fn parse_references_response(resp: Option<Vec<Location>>) -> Vec<ReferenceLocation> {
    let Some(locs) = resp else {
        return Vec::new();
    };
    locs.into_iter()
        .filter_map(|loc| {
            let path = crate::uri_to_path(&loc.uri)?;
            Some(ReferenceLocation {
                path,
                line: loc.range.start.line as usize,
                col_start: loc.range.start.character as usize,
                col_end: loc.range.end.character as usize,
            })
        })
        .collect()
}

pub fn parse_references_response_value(value: serde_json::Value) -> Vec<ReferenceLocation> {
    if value.is_null() {
        return Vec::new();
    }
    serde_json::from_value::<Vec<Location>>(value)
        .map(|locs| parse_references_response(Some(locs)))
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrepareRenameInfo {
    pub range: Option<RangeDto>,
    pub placeholder: Option<String>,
}

pub fn parse_prepare_rename_response(
    resp: Option<PrepareRenameResponse>,
) -> Result<Option<PrepareRenameInfo>, String> {
    match resp {
        None => Ok(None),
        Some(PrepareRenameResponse::Range(range)) => Ok(Some(PrepareRenameInfo {
            range: Some(RangeDto::from(range)),
            placeholder: None,
        })),
        Some(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder }) => {
            Ok(Some(PrepareRenameInfo {
                range: Some(RangeDto::from(range)),
                placeholder: Some(placeholder),
            }))
        }
        Some(PrepareRenameResponse::DefaultBehavior { default_behavior }) => {
            if default_behavior {
                Ok(Some(PrepareRenameInfo::default()))
            } else {
                Err("rename not available at position".to_string())
            }
        }
    }
}

pub fn parse_prepare_rename_response_value(
    value: serde_json::Value,
) -> Result<Option<PrepareRenameInfo>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let parsed: PrepareRenameResponse = serde_json::from_value(value)
        .map_err(|err| format!("invalid prepareRename response: {err}"))?;
    parse_prepare_rename_response(Some(parsed))
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedWorkspaceEdit {
    pub edits_by_path: Vec<(PathBuf, Vec<Utf16TextEdit>)>,
    pub unsupported_ops: Vec<String>,
}

fn text_edit_to_utf16(edit: &lsp_types::TextEdit) -> Utf16TextEdit {
    Utf16TextEdit {
        start_line: edit.range.start.line as usize,
        start_utf16: edit.range.start.character,
        end_line: edit.range.end.line as usize,
        end_utf16: edit.range.end.character,
        new_text: edit.new_text.clone(),
    }
}

fn collect_document_edit(
    doc_edit: TextDocumentEdit,
    by_path: &mut HashMap<PathBuf, Vec<Utf16TextEdit>>,
) -> Result<(), String> {
    let path = crate::uri_to_path(&doc_edit.text_document.uri)
        .ok_or_else(|| "workspace edit contains a non-file URI".to_string())?;
    let entry = by_path.entry(path).or_default();
    for edit in doc_edit.edits {
        match edit {
            OneOf::Left(edit) => entry.push(text_edit_to_utf16(&edit)),
            OneOf::Right(annotated) => entry.push(text_edit_to_utf16(&annotated.text_edit)),
        }
    }
    Ok(())
}

/// Parses both `WorkspaceEdit::changes` and `document_changes`, collecting unsupported
/// resource operations instead of applying anything partially.
pub fn parse_workspace_edit(edit: &WorkspaceEdit) -> Result<ParsedWorkspaceEdit, String> {
    let mut by_path: HashMap<PathBuf, Vec<Utf16TextEdit>> = HashMap::new();
    let mut unsupported_ops = Vec::new();

    if let Some(doc_changes) = &edit.document_changes {
        match doc_changes {
            DocumentChanges::Edits(edits) => {
                for doc_edit in edits.clone() {
                    collect_document_edit(doc_edit, &mut by_path)?;
                }
            }
            DocumentChanges::Operations(ops) => {
                for op in ops {
                    match op {
                        DocumentChangeOperation::Edit(doc_edit) => {
                            collect_document_edit(doc_edit.clone(), &mut by_path)?;
                        }
                        DocumentChangeOperation::Op(resource_op) => match resource_op {
                            ResourceOp::Create(create) => {
                                unsupported_ops.push(format!("create {}", create.uri.as_str()));
                            }
                            ResourceOp::Rename(rename) => unsupported_ops.push(format!(
                                "rename {} -> {}",
                                rename.old_uri.as_str(),
                                rename.new_uri.as_str()
                            )),
                            ResourceOp::Delete(delete) => {
                                unsupported_ops.push(format!("delete {}", delete.uri.as_str()));
                            }
                        },
                    }
                }
            }
        }
    } else if let Some(changes) = &edit.changes {
        for (uri, edits) in changes {
            let path = crate::uri_to_path(uri)
                .ok_or_else(|| "workspace edit contains a non-file URI".to_string())?;
            let entry = by_path.entry(path).or_default();
            entry.extend(edits.iter().map(text_edit_to_utf16));
        }
    }

    let mut edits_by_path: Vec<(PathBuf, Vec<Utf16TextEdit>)> = by_path.into_iter().collect();
    edits_by_path.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(ParsedWorkspaceEdit {
        edits_by_path,
        unsupported_ops,
    })
}

pub fn parse_workspace_edit_value(value: serde_json::Value) -> Result<ParsedWorkspaceEdit, String> {
    if value.is_null() {
        return Ok(ParsedWorkspaceEdit::default());
    }
    let edit: WorkspaceEdit =
        serde_json::from_value(value).map_err(|err| format!("invalid rename edit: {err}"))?;
    parse_workspace_edit(&edit)
}

pub fn symbol_kind_tag(kind: SymbolKind) -> (&'static str, &'static str) {
    if kind == SymbolKind::FUNCTION {
        ("fn", "function")
    } else if kind == SymbolKind::METHOD || kind == SymbolKind::CONSTRUCTOR {
        ("mt", "function")
    } else if kind == SymbolKind::STRUCT {
        ("st", "type")
    } else if kind == SymbolKind::ENUM {
        ("en", "type")
    } else if kind == SymbolKind::TYPE_PARAMETER {
        ("tr", "type")
    } else if kind == SymbolKind::INTERFACE {
        ("if", "type")
    } else if kind == SymbolKind::CLASS || kind == SymbolKind::OBJECT {
        ("cl", "type")
    } else if kind == SymbolKind::MODULE || kind == SymbolKind::FILE {
        ("md", "module")
    } else if kind == SymbolKind::NAMESPACE || kind == SymbolKind::PACKAGE {
        ("ns", "module")
    } else if kind == SymbolKind::CONSTANT {
        ("cn", "constant")
    } else if kind == SymbolKind::PROPERTY {
        ("pr", "variable")
    } else if kind == SymbolKind::FIELD {
        ("fld", "variable")
    } else {
        ("var", "variable")
    }
}

fn document_symbol_to_outline(sym: &DocumentSymbol, container: &str) -> OutlineSymbol {
    let (kind_tag, kind_group) = symbol_kind_tag(sym.kind);
    OutlineSymbol {
        name: sym.name.clone(),
        container_name: container.to_string(),
        kind_tag: kind_tag.to_string(),
        kind_group: kind_group.to_string(),
        line: sym.selection_range.start.line as usize,
        utf16_col: sym.selection_range.start.character,
        end_line: sym.selection_range.end.line as usize,
        end_utf16_col: sym.selection_range.end.character,
        depth: 0,
    }
}

fn doc_symbol_to_node(sym: &DocumentSymbol, container: &str) -> OutlineSymbolNode {
    let next_container = if container.is_empty() {
        sym.name.clone()
    } else {
        format!("{container}::{}", sym.name)
    };
    let children = sym
        .children
        .as_ref()
        .map(|kids| {
            kids.iter()
                .map(|kid| doc_symbol_to_node(kid, &next_container))
                .collect()
        })
        .unwrap_or_default();
    OutlineSymbolNode::new(document_symbol_to_outline(sym, container), children)
}

pub fn parse_document_symbols_response(resp: Option<DocumentSymbolResponse>) -> Vec<OutlineSymbol> {
    match resp {
        None => Vec::new(),
        Some(DocumentSymbolResponse::Nested(symbols)) => {
            let nodes = symbols
                .iter()
                .map(|s| doc_symbol_to_node(s, ""))
                .collect::<Vec<_>>();
            flatten_outline_nodes(nodes)
        }
        Some(DocumentSymbolResponse::Flat(symbols)) => {
            let mut out: Vec<OutlineSymbol> = symbols
                .into_iter()
                .map(
                    |SymbolInformation {
                         name,
                         kind,
                         location,
                         container_name,
                         ..
                     }| {
                        let (kind_tag, kind_group) = symbol_kind_tag(kind);
                        OutlineSymbol {
                            name,
                            container_name: container_name.unwrap_or_default(),
                            kind_tag: kind_tag.to_string(),
                            kind_group: kind_group.to_string(),
                            line: location.range.start.line as usize,
                            utf16_col: location.range.start.character,
                            end_line: location.range.end.line as usize,
                            end_utf16_col: location.range.end.character,
                            depth: 0,
                        }
                    },
                )
                .collect();
            sort_outline_symbols(&mut out);
            out
        }
    }
}

pub fn parse_document_symbols_response_value(
    value: serde_json::Value,
) -> Result<Vec<OutlineSymbol>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let resp: DocumentSymbolResponse = serde_json::from_value(value)
        .map_err(|err| format!("invalid documentSymbol response: {err}"))?;
    Ok(parse_document_symbols_response(Some(resp)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandDto {
    pub title: String,
    pub command: String,
    pub arguments: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodeActionItem {
    pub title: String,
    pub kind_tag: String,
    pub kind_group: String,
    pub is_preferred: bool,
    pub disabled_reason: Option<String>,
    pub edit: Option<ParsedWorkspaceEdit>,
    pub command: Option<CommandDto>,
    pub needs_resolve: bool,
    pub raw_json: Option<serde_json::Value>,
}

pub fn code_action_kind_tag(kind: Option<&str>) -> (&'static str, &'static str) {
    let kind = kind.unwrap_or("").trim();
    if kind == "quickfix" || kind.starts_with("quickfix.") {
        ("fix", "quickfix")
    } else if kind == "refactor" || kind.starts_with("refactor.") {
        ("ref", "refactor")
    } else if kind == "source" || kind.starts_with("source.") {
        ("src", "source")
    } else {
        ("act", "action")
    }
}

fn command_to_dto(command: lsp_types::Command) -> CommandDto {
    CommandDto {
        title: command.title,
        command: command.command,
        arguments: command.arguments,
    }
}

fn code_action_item_from_value(
    value: serde_json::Value,
    raw_json: Option<serde_json::Value>,
) -> Result<Option<CodeActionItem>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let parsed: CodeActionOrCommand =
        serde_json::from_value(value).map_err(|err| format!("invalid codeAction item: {err}"))?;
    match parsed {
        CodeActionOrCommand::Command(command) => {
            let title = command.title.clone();
            Ok(Some(CodeActionItem {
                title,
                kind_tag: "act".to_string(),
                kind_group: "action".to_string(),
                is_preferred: false,
                disabled_reason: None,
                edit: None,
                command: Some(command_to_dto(command)),
                needs_resolve: false,
                raw_json,
            }))
        }
        CodeActionOrCommand::CodeAction(action) => {
            let kind_str = action.kind.as_ref().map(|k| k.as_str().to_string());
            let (kind_tag, kind_group) = code_action_kind_tag(kind_str.as_deref());
            let disabled_reason = action.disabled.as_ref().map(|d| d.reason.clone());
            let edit = match &action.edit {
                Some(edit) => match parse_workspace_edit(edit) {
                    Ok(parsed) => Some(parsed),
                    Err(err) => {
                        return Ok(Some(CodeActionItem {
                            title: action.title.clone(),
                            kind_tag: kind_tag.to_string(),
                            kind_group: kind_group.to_string(),
                            is_preferred: action.is_preferred.unwrap_or(false),
                            disabled_reason: Some(err),
                            edit: None,
                            command: None,
                            needs_resolve: false,
                            raw_json,
                        }));
                    }
                },
                None => None,
            };
            let command = action.command.map(command_to_dto);
            let needs_resolve = edit.is_none() && command.is_none();
            Ok(Some(CodeActionItem {
                title: action.title,
                kind_tag: kind_tag.to_string(),
                kind_group: kind_group.to_string(),
                is_preferred: action.is_preferred.unwrap_or(false),
                disabled_reason,
                edit,
                command,
                needs_resolve,
                raw_json,
            }))
        }
    }
}

fn code_action_rank(group: &str) -> u8 {
    match group {
        "quickfix" => 0,
        "refactor" => 1,
        "source" => 2,
        _ => 3,
    }
}

pub fn parse_code_actions_response_value(
    value: serde_json::Value,
) -> Result<Vec<CodeActionItem>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let arr = value
        .as_array()
        .ok_or_else(|| "codeAction response is not an array".to_string())?;
    let mut actions = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(action) = code_action_item_from_value(item.clone(), Some(item.clone()))? {
            actions.push(action);
        }
    }
    actions.sort_by(|a, b| {
        (!a.is_preferred)
            .cmp(&!b.is_preferred)
            .then_with(|| code_action_rank(&a.kind_group).cmp(&code_action_rank(&b.kind_group)))
            .then_with(|| a.title.cmp(&b.title))
    });
    Ok(actions)
}

pub fn parse_code_action_item_value(
    value: serde_json::Value,
) -> Result<Option<CodeActionItem>, String> {
    let raw = (!value.is_null()).then(|| value.clone());
    code_action_item_from_value(value, raw)
}

pub fn parse_formatting_response_value(
    value: serde_json::Value,
) -> Result<Vec<Utf16TextEdit>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let edits: Vec<TextEdit> = serde_json::from_value(value)
        .map_err(|err| format!("invalid formatting response: {err}"))?;
    Ok(edits.iter().map(text_edit_to_utf16).collect())
}

#[allow(deprecated)]
#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{CompletionList, InsertReplaceEdit, InsertTextFormat, Position, TextEdit};

    #[test]
    fn completion_array_and_list_parsing_caps_and_sorts() {
        let items = vec![
            CompletionItem {
                label: "zeta".to_string(),
                sort_text: Some("b".to_string()),
                kind: Some(CompletionItemKind::FUNCTION),
                detail: Some("fn zeta()".to_string()),
                documentation: Some(Documentation::String("docs for zeta".to_string())),
                ..Default::default()
            },
            CompletionItem {
                label: "alpha".to_string(),
                sort_text: Some("a".to_string()),
                kind: Some(CompletionItemKind::VARIABLE),
                ..Default::default()
            },
            CompletionItem {
                label: "lambda".to_string(),
                kind: Some(CompletionItemKind::KEYWORD),
                ..Default::default()
            },
        ];
        let array = parse_completion_response(CompletionResponse::Array(items.clone()), 2);
        assert!(!array.is_incomplete);
        assert_eq!(array.items.len(), 2);
        assert_eq!(array.items[0].label, "alpha");
        assert_eq!(array.items[0].kind_tag, "var");
        assert_eq!(array.items[1].label, "zeta");
        assert_eq!(array.items[1].kind_tag, "fn");
        assert_eq!(array.items[1].detail, "fn zeta()");
        assert_eq!(array.items[1].documentation_preview, "docs for zeta");
        assert_eq!(array.items[1].insert_text, "zeta");

        let list = parse_completion_response(
            CompletionResponse::List(CompletionList {
                is_incomplete: true,
                items,
            }),
            10,
        );
        assert!(list.is_incomplete);
        assert_eq!(list.items.len(), 3);
        // sort_text fallback label: alpha a, zeta b, lambda label lambda (after b)
        assert_eq!(list.items[0].label, "alpha");
        assert_eq!(list.items[1].label, "zeta");
        assert_eq!(list.items[2].label, "lambda");
    }

    #[test]
    fn completion_text_edit_vs_insert_replace_extraction() {
        // TextEdit replacing PHP `$var` prefix (no doubling of "$")
        let php = CompletionItem {
            label: "title".to_string(),
            kind: Some(CompletionItemKind::PROPERTY),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: Range::new(Position::new(2, 1), Position::new(2, 4)),
                new_text: "$title".to_string(),
            })),
            ..Default::default()
        };
        let parsed = parse_completion_response(CompletionResponse::Array(vec![php]), 100);
        assert_eq!(parsed.items[0].insert_text, "$title");
        assert_eq!(parsed.items[0].kind_tag, "pr");
        assert_eq!(
            parsed.items[0].text_edit_range,
            Some(RangeDto {
                start_line: 2,
                start_character: 1,
                end_line: 2,
                end_character: 4
            })
        );

        // InsertReplaceEdit uses the replace range for accepting completions
        let rust = CompletionItem {
            label: "iter".to_string(),
            kind: Some(CompletionItemKind::METHOD),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            text_edit: Some(CompletionTextEdit::InsertAndReplace(InsertReplaceEdit {
                new_text: "iter_mut(${0})".to_string(),
                insert: Range::new(Position::new(4, 5), Position::new(4, 5)),
                replace: Range::new(Position::new(4, 2), Position::new(4, 6)),
            })),
            ..Default::default()
        };
        let parsed = parse_completion_response(CompletionResponse::Array(vec![rust]), 100);
        assert_eq!(parsed.items[0].insert_text, "iter_mut(${0})");
        assert!(parsed.items[0].is_snippet);
        assert_eq!(
            parsed.items[0].text_edit_range,
            Some(RangeDto {
                start_line: 4,
                start_character: 2,
                end_line: 4,
                end_character: 6
            })
        );
    }

    #[test]
    fn hover_contents_variants_and_range() {
        let scalar = parse_hover_response(Hover {
            contents: HoverContents::Scalar(MarkedString::String("scalar docs".to_string())),
            range: Some(Range::new(Position::new(1, 2), Position::new(1, 5))),
        });
        assert_eq!(scalar.raw_markdown, "scalar docs");
        assert_eq!(
            scalar.range,
            Some(RangeDto {
                start_line: 1,
                start_character: 2,
                end_line: 1,
                end_character: 5
            })
        );

        let array = parse_hover_response(Hover {
            contents: HoverContents::Array(vec![
                MarkedString::LanguageString(lsp_types::LanguageString {
                    language: "rust".to_string(),
                    value: "fn f()".to_string(),
                }),
                MarkedString::String("more".to_string()),
            ]),
            range: None,
        });
        assert_eq!(array.raw_markdown, "```rust\nfn f()\n```\n\nmore");
        assert_eq!(array.range, None);

        let markup = parse_hover_response(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: lsp_types::MarkupKind::Markdown,
                value: "**bold** `code`".to_string(),
            }),
            range: None,
        });
        assert_eq!(markup.raw_markdown, "**bold** `code`");
    }

    #[test]
    fn cancel_request_framing() {
        let notif = cancel_request_notification(42);
        assert_eq!(notif["jsonrpc"], "2.0");
        assert_eq!(notif["method"], "$/cancelRequest");
        assert_eq!(notif["params"]["id"], 42);
    }
    #[test]
    fn capabilities_parsing_via_client_helpers_are_tested_elsewhere_and_rename_prepare_shapes() {
        use lsp_types::{Position, Range};
        let range = Range::new(Position::new(1, 2), Position::new(1, 5));
        let r1 = parse_prepare_rename_response(Some(PrepareRenameResponse::Range(range)))
            .unwrap()
            .unwrap();
        assert_eq!(r1.range, Some(RangeDto::from(range)));
        assert_eq!(r1.placeholder, None);

        let r2 = parse_prepare_rename_response(Some(PrepareRenameResponse::RangeWithPlaceholder {
            range,
            placeholder: "name".to_string(),
        }))
        .unwrap()
        .unwrap();
        assert_eq!(r2.placeholder.as_deref(), Some("name"));

        let r3 = parse_prepare_rename_response(Some(PrepareRenameResponse::DefaultBehavior {
            default_behavior: true,
        }))
        .unwrap()
        .unwrap();
        assert_eq!(r3.range, None);
        assert!(
            parse_prepare_rename_response(Some(PrepareRenameResponse::DefaultBehavior {
                default_behavior: false
            }))
            .is_err()
        );
    }

    #[test]
    fn references_null_and_array_handling() {
        assert!(parse_references_response(None).is_empty());
        let uri = crate::path_to_uri(std::path::Path::new("/tmp/a.rs")).unwrap();
        let locs = vec![
            Location::new(
                uri.clone(),
                lsp_types::Range::new(
                    lsp_types::Position::new(2, 4),
                    lsp_types::Position::new(2, 8),
                ),
            ),
            Location::new(
                uri,
                lsp_types::Range::new(
                    lsp_types::Position::new(5, 1),
                    lsp_types::Position::new(5, 2),
                ),
            ),
        ];
        let parsed = parse_references_response(Some(locs));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].line, 2);
        assert_eq!(parsed[0].col_start, 4);
        assert_eq!(parsed[0].col_end, 8);
    }

    #[test]
    fn workspace_edit_changes_and_document_changes_with_resource_warning() {
        use lsp_types::{
            CreateFile, OptionalVersionedTextDocumentIdentifier, Position, Range, TextEdit,
        };
        let uri = crate::path_to_uri(std::path::Path::new("/tmp/a.rs")).unwrap();
        let text_edit = TextEdit {
            range: Range::new(Position::new(0, 1), Position::new(0, 2)),
            new_text: "x".to_string(),
        };
        #[allow(clippy::mutable_key_type)]
        let mut changes = std::collections::HashMap::new();
        changes.insert(uri.clone(), vec![text_edit.clone()]);
        let edit = WorkspaceEdit {
            changes: Some(changes),
            document_changes: None,
            ..Default::default()
        };
        let parsed = parse_workspace_edit(&edit).unwrap();
        assert_eq!(parsed.edits_by_path.len(), 1);
        assert_eq!(parsed.edits_by_path[0].1.len(), 1);
        assert!(parsed.unsupported_ops.is_empty());

        let doc_edit = TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier {
                uri: uri.clone(),
                version: Some(4),
            },
            edits: vec![OneOf::Left(text_edit)],
        };
        let create = CreateFile {
            uri,
            options: None,
            annotation_id: None,
        };
        let edit = WorkspaceEdit {
            changes: None,
            document_changes: Some(DocumentChanges::Operations(vec![
                DocumentChangeOperation::Edit(doc_edit),
                DocumentChangeOperation::Op(ResourceOp::Create(create)),
            ])),
            ..Default::default()
        };
        let parsed = parse_workspace_edit(&edit).unwrap();
        assert_eq!(parsed.edits_by_path[0].1.len(), 1);
        assert_eq!(parsed.unsupported_ops.len(), 1);
        assert!(parsed.unsupported_ops[0].contains("create"));
    }

    #[test]
    fn document_symbol_nested_and_flat_parsing() {
        use lsp_types::{DocumentSymbol, Location, Position, Range, SymbolInformation, SymbolKind};
        let range = Range::new(Position::new(1, 0), Position::new(3, 0));
        let sel = Range::new(Position::new(1, 4), Position::new(1, 7));
        let nested = DocumentSymbol {
            name: "Type".to_string(),
            detail: None,
            kind: SymbolKind::STRUCT,
            tags: None,
            deprecated: None,
            range,
            selection_range: sel,
            children: Some(vec![DocumentSymbol {
                name: "method".to_string(),
                detail: None,
                kind: SymbolKind::METHOD,
                tags: None,
                deprecated: None,
                range: Range::new(Position::new(2, 0), Position::new(2, 10)),
                selection_range: Range::new(Position::new(2, 4), Position::new(2, 8)),
                children: None,
            }]),
        };
        let parsed =
            parse_document_symbols_response(Some(DocumentSymbolResponse::Nested(vec![nested])));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].kind_tag, "st");
        assert_eq!(parsed[1].container_name, "Type");
        assert_eq!(parsed[1].name, "method");
        assert_eq!(parsed[1].kind_tag, "mt");
        assert_eq!(parsed[1].depth, 1);
        assert_eq!(parsed[1].line, 2);
        assert_eq!(parsed[1].utf16_col, 4);

        let uri = crate::path_to_uri(std::path::Path::new("/tmp/a.rs")).unwrap();
        let flat = parse_document_symbols_response(Some(DocumentSymbolResponse::Flat(vec![
            SymbolInformation {
                name: "b".to_string(),
                kind: SymbolKind::FUNCTION,
                tags: None,
                deprecated: None,
                location: Location::new(
                    uri.clone(),
                    Range::new(Position::new(5, 0), Position::new(5, 2)),
                ),
                container_name: Some("Mod".to_string()),
            },
            SymbolInformation {
                name: "a".to_string(),
                kind: SymbolKind::CONSTANT,
                tags: None,
                deprecated: None,
                location: Location::new(uri, Range::new(Position::new(1, 0), Position::new(1, 1))),
                container_name: None,
            },
        ])));
        assert_eq!(flat.len(), 2);
        assert_eq!(flat[0].name, "a");
        assert_eq!(flat[0].kind_tag, "cn");
        assert_eq!(flat[1].container_name, "Mod");
    }

    #[test]
    fn code_action_parsing_command_vs_code_action_sorting_and_kind_tags() {
        let value = serde_json::json!([
            {
                "title": "Organize imports",
                "kind": "source.organizeImports",
                "command": { "title": "organize", "command": "rust-analyzer.organizeImports", "arguments": [] }
            },
            {
                "title": "Extract variable",
                "kind": "refactor.extract",
                "edit": {
                    "changes": {
                        "file:///tmp/a.rs": [{
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                            "newText": "x"
                        }]
                    }
                }
            },
            {
                "title": "Import HashMap",
                "kind": "quickfix",
                "isPreferred": true,
                "edit": { "changes": {} }
            },
            {
                "title": "Run standalone command",
                "command": "my.command",
                "arguments": [1]
            }
        ]);
        let actions = parse_code_actions_response_value(value).unwrap();
        assert_eq!(actions.len(), 4);
        assert_eq!(actions[0].title, "Import HashMap");
        assert_eq!(actions[0].kind_tag, "fix");
        assert!(actions[0].is_preferred);
        assert_eq!(actions[1].kind_tag, "ref");
        assert_eq!(actions[2].kind_tag, "src");
        assert!(actions[2].command.is_some());
        assert_eq!(actions[3].kind_tag, "act");
        assert_eq!(actions[3].command.as_ref().unwrap().command, "my.command");
        assert!(actions[3].edit.is_none());
    }

    #[test]
    fn formatting_response_null_empty_multi_edit_and_error() {
        assert!(
            parse_formatting_response_value(serde_json::Value::Null)
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_formatting_response_value(serde_json::json!([]))
                .unwrap()
                .is_empty()
        );
        let edits = parse_formatting_response_value(serde_json::json!([
            { "range": { "start": { "line": 0, "character": 1 }, "end": { "line": 0, "character": 2 } }, "newText": "a" },
            { "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 3 } }, "newText": "b" }
        ]))
        .unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(edits[1].start_line, 1);
        assert_eq!(edits[1].end_utf16, 3);
        assert!(parse_formatting_response_value(serde_json::json!({"bad": true})).is_err());
    }
}
