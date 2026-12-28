pub mod features;
pub mod manager;
pub mod protocol;
pub mod transport;

pub use features::{
    CodeActionItem, CommandDto, CompletionCandidate, HoverInfo, ParsedCompletion,
    ParsedOrganizeImports, ParsedWorkspaceEdit, PrepareRenameInfo, RangeDto,
    cancel_request_notification, code_action_kind_tag, completion_kind_tag,
    hover_contents_to_markdown, parse_call_hierarchy_incoming_value,
    parse_call_hierarchy_outgoing_value, parse_call_hierarchy_prepare_value,
    parse_code_action_item_value, parse_code_actions_response_value, parse_completion_response,
    parse_completion_response_value, parse_document_highlights_response_value,
    parse_document_symbols_response, parse_document_symbols_response_value,
    parse_formatting_response_value, parse_formatting_response_value_with_encoding,
    parse_hover_response, parse_hover_response_value, parse_inlay_hints_response_value,
    parse_locations_value, parse_organize_imports_response_value, parse_prepare_rename_response,
    parse_prepare_rename_response_value, parse_semantic_tokens_response_value,
    parse_signature_help_response_value, parse_type_hierarchy_items_value, parse_workspace_edit,
    parse_workspace_edit_value, parse_workspace_symbols_response_value, symbol_kind_tag,
};
pub use manager::{
    LspManager, LspServerKind, LspStatus, OpenDocument, ResolvedServerConfig,
    language_id_for_language, language_id_for_path, resolve_lsp_server_config,
    server_kind_for_language, server_kind_for_path,
};

use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use lsp_types;
pub use lumen_core::{DiagnosticItem, DiagnosticSeverity, normalize_path};
pub use protocol::{
    LocationTarget, LspError, PositionEncoding, char_col_to_lsp_col, decode_semantic_tokens_data,
    extract_semantic_tokens_legend, lsp_col_to_byte_in_line, lsp_col_to_char_col,
    lsp_col_to_utf16_col, parse_goto_definition_response, parse_locations_response,
    parse_locations_response_value, parse_publish_diagnostics, parse_publish_diagnostics_with_text,
    path_to_uri, uri_to_path,
};

#[cfg_attr(not(windows), allow(dead_code))]
const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Resolves an executable name to a concrete path on Windows and wraps `.cmd`/`.bat`
/// shims through `cmd.exe /C`. On non-Windows platforms this is a no-op.
pub fn resolve_program_for_spawn(
    program: &str,
    args: &[String],
    is_windows: bool,
    path_env: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> (String, Vec<String>) {
    if !is_windows {
        return (program.to_string(), args.to_vec());
    }

    let resolved = find_windows_executable(program, path_env, pathext)
        .unwrap_or_else(|| PathBuf::from(program));
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if matches!(ext.as_deref(), Some("cmd") | Some("bat")) {
        let mut wrapped = Vec::with_capacity(args.len() + 2);
        wrapped.push("/C".to_string());
        wrapped.push(resolved.to_string_lossy().into_owned());
        wrapped.extend(args.iter().cloned());
        ("cmd.exe".to_string(), wrapped)
    } else {
        (resolved.to_string_lossy().into_owned(), args.to_vec())
    }
}

fn find_windows_executable(
    program: &str,
    path_env: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> Option<PathBuf> {
    let extra_exts: Vec<String> = pathext
        .and_then(|p| p.to_str())
        .map(|p| {
            p.split(';')
                .filter(|s| !s.trim().is_empty())
                .map(|s| {
                    let s = s.trim();
                    if s.starts_with('.') {
                        s.to_ascii_lowercase()
                    } else {
                        format!(".{}", s.to_ascii_lowercase())
                    }
                })
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| {
            vec![
                ".exe".to_string(),
                ".cmd".to_string(),
                ".bat".to_string(),
                ".com".to_string(),
            ]
        });

    let has_ext = Path::new(program).extension().is_some();
    let candidate_has_sep = program.contains('/') || program.contains('\\');
    let mut candidates = Vec::new();
    if candidate_has_sep || has_ext {
        let p = PathBuf::from(program);
        if p.is_file() {
            return Some(p);
        }
        if !has_ext {
            for ext in &extra_exts {
                let mut with_ext = p.clone().into_os_string();
                with_ext.push(ext);
                let q = PathBuf::from(with_ext);
                if q.is_file() {
                    return Some(q);
                }
            }
        }
        return None;
    }

    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        let base = dir.join(program);
        if base.is_file() {
            candidates.push(base.clone());
        }
        for ext in &extra_exts {
            let mut with_ext = base.clone().into_os_string();
            with_ext.push(ext);
            let q = PathBuf::from(with_ext);
            if q.is_file() {
                candidates.push(q);
            }
        }
        if let Some(first) = candidates.first() {
            return Some(first.clone());
        }
    }
    None
}

const DID_CHANGE_DEBOUNCE: Duration = Duration::from_millis(200);
const SHUTDOWN_RESPONSE_TIMEOUT: Duration = Duration::from_millis(500);
const CHILD_EXIT_TIMEOUT: Duration = Duration::from_millis(200);
const HIERARCHY_CACHE_MAX_ENTRIES: usize = 512;

type HierarchyCacheKey = (PathBuf, usize, u32);

struct BoundedHierarchyCache<V> {
    map: HashMap<HierarchyCacheKey, V>,
    order: VecDeque<HierarchyCacheKey>,
    max_entries: usize,
}

impl<V> BoundedHierarchyCache<V> {
    fn new(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(1),
        }
    }

    fn get(&self, key: &HierarchyCacheKey) -> Option<&V> {
        self.map.get(key)
    }

    fn insert(&mut self, key: HierarchyCacheKey, value: V) {
        if let Some(existing) = self.map.get_mut(&key) {
            *existing = value;
            return;
        }
        while self.map.len() >= self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, value);
    }

    fn remove_path(&mut self, norm_path: &Path) {
        self.map.retain(|(p, _, _), _| p.as_path() != norm_path);
        self.order.retain(|(p, _, _)| p.as_path() != norm_path);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClientState {
    #[default]
    Disconnected,
    Initializing,
    Ready,
    Error,
}

impl ClientState {
    fn to_u8(self) -> u8 {
        match self {
            Self::Disconnected => 0,
            Self::Initializing => 1,
            Self::Ready => 2,
            Self::Error => 3,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Initializing,
            2 => Self::Ready,
            3 => Self::Error,
            _ => Self::Disconnected,
        }
    }
}

fn encoding_to_u8(enc: PositionEncoding) -> u8 {
    match enc {
        PositionEncoding::Utf8 => 0,
        PositionEncoding::Utf16 => 1,
        PositionEncoding::Utf32 => 2,
    }
}

fn encoding_from_u8(v: u8) -> PositionEncoding {
    match v {
        0 => PositionEncoding::Utf8,
        2 => PositionEncoding::Utf32,
        _ => PositionEncoding::Utf16,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerConfig {
    pub program: String,
    pub args: Vec<String>,
}

impl LspServerConfig {
    pub fn rust_analyzer() -> Self {
        Self {
            program: "rust-analyzer".to_string(),
            args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSymbolItem {
    pub name: String,
    pub kind_tag: &'static str,
    pub container_name: Option<String>,
    pub target: LocationTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterInfo {
    pub label: String,
    pub documentation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureInfo {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<ParameterInfo>,
    pub active_parameter: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureHelpInfo {
    pub signatures: Vec<SignatureInfo>,
    pub active_signature: Option<u32>,
    pub active_parameter: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyItemInfo {
    pub name: String,
    pub kind_tag: &'static str,
    pub detail: Option<String>,
    pub target: LocationTarget,
    pub selection_line: usize,
    pub selection_col_utf16: u32,
    pub children: Vec<HierarchyItemInfo>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum LspEvent {
    Initialized {
        position_encoding: PositionEncoding,
    },
    Diagnostics {
        path: PathBuf,
        diagnostics: Vec<DiagnosticItem>,
    },
    DefinitionResult {
        request_id: u64,
        target: Option<LocationTarget>,
    },
    ReferencesResult {
        request_id: u64,
        targets: Vec<LocationTarget>,
        error: Option<String>,
    },
    ImplementationResult {
        request_id: u64,
        targets: Vec<LocationTarget>,
        error: Option<String>,
    },
    TypeDefinitionResult {
        request_id: u64,
        targets: Vec<LocationTarget>,
        error: Option<String>,
    },
    WorkspaceSymbolsResult {
        request_id: u64,
        symbols: Vec<WorkspaceSymbolItem>,
        error: Option<String>,
    },
    SignatureHelpResult {
        request_id: u64,
        info: Option<SignatureHelpInfo>,
        error: Option<String>,
    },
    InlayHintsResult {
        request_id: u64,
        path: PathBuf,
        hints: Vec<lumen_core::InlayHintItem>,
        error: Option<String>,
    },
    DocumentHighlightResult {
        request_id: u64,
        path: PathBuf,
        highlights: Vec<lumen_core::DocumentHighlightItem>,
        error: Option<String>,
    },
    SemanticTokensResult {
        request_id: u64,
        path: PathBuf,
        data: Vec<u32>,
        result_id: Option<String>,
        error: Option<String>,
    },
    CallHierarchyResult {
        request_id: u64,
        items: Vec<HierarchyItemInfo>,
        error: Option<String>,
    },
    TypeHierarchyResult {
        request_id: u64,
        items: Vec<HierarchyItemInfo>,
        error: Option<String>,
    },
    OrganizeImportsResult {
        request_id: u64,
        edits: Vec<lumen_core::Utf16TextEdit>,
        error: Option<String>,
    },
    CompletionResult {
        request_id: u64,
        items: Vec<crate::CompletionCandidate>,
        is_incomplete: bool,
    },
    HoverResult {
        request_id: u64,
        info: Option<crate::HoverInfo>,
    },
    PrepareRenameResult {
        request_id: u64,
        range: Option<crate::RangeDto>,
        placeholder: Option<String>,
        error: Option<String>,
    },
    RenameResult {
        request_id: u64,
        edits_by_path: Vec<(PathBuf, Vec<lumen_core::Utf16TextEdit>)>,
        unsupported_ops: Vec<String>,
        error: Option<String>,
    },
    DocumentSymbolsResult {
        request_id: u64,
        symbols: Vec<lumen_core::OutlineSymbol>,
        error: Option<String>,
    },
    CodeActionsResult {
        request_id: u64,
        actions: Vec<crate::CodeActionItem>,
        error: Option<String>,
    },
    CodeActionResolved {
        request_id: u64,
        action: Option<crate::CodeActionItem>,
        error: Option<String>,
    },
    ExecuteCommandResult {
        request_id: u64,
        ok: bool,
        error: Option<String>,
    },
    FormatResult {
        request_id: u64,
        edits: Vec<lumen_core::Utf16TextEdit>,
        timed_out: bool,
        error: Option<String>,
    },
    Error {
        message: String,
    },
    Exited {
        clean: bool,
    },
}

enum CoordMsg {
    Incoming(serde_json::Value),
    ReaderClosed(Option<String>),
    DidOpen {
        path: PathBuf,
        language_id: String,
        text: String,
    },
    DidChange {
        path: PathBuf,
        text: String,
    },
    DidSave {
        path: PathBuf,
        text: Option<String>,
    },
    DidClose {
        path: PathBuf,
    },
    RequestDefinition {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestReferences {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
        include_declaration: bool,
    },
    RequestImplementation {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestTypeDefinition {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestWorkspaceSymbols {
        request_id: u64,
        query: String,
    },
    RequestSignatureHelp {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
        trigger_char: Option<String>,
    },
    RequestInlayHints {
        request_id: u64,
        path: PathBuf,
        start_line: usize,
        end_line: usize,
    },
    RequestDocumentHighlight {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestSemanticTokensFull {
        request_id: u64,
        path: PathBuf,
    },
    RequestCallHierarchy {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestCallHierarchyIncoming {
        request_id: u64,
        path: PathBuf,
        selection_line: usize,
        selection_col_utf16: u32,
    },
    RequestCallHierarchyOutgoing {
        request_id: u64,
        path: PathBuf,
        selection_line: usize,
        selection_col_utf16: u32,
    },
    RequestTypeHierarchy {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestTypeHierarchySupertypes {
        request_id: u64,
        path: PathBuf,
        selection_line: usize,
        selection_col_utf16: u32,
    },
    RequestTypeHierarchySubtypes {
        request_id: u64,
        path: PathBuf,
        selection_line: usize,
        selection_col_utf16: u32,
    },
    RequestCompletion {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestHover {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestPrepareRename {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
    },
    RequestRename {
        request_id: u64,
        path: PathBuf,
        line: usize,
        col_chars: usize,
        new_name: String,
    },
    RequestDocumentSymbols {
        request_id: u64,
        path: PathBuf,
    },
    RequestCodeActions {
        request_id: u64,
        path: PathBuf,
        start_line: usize,
        start_col_chars: usize,
        end_line: usize,
        end_col_chars: usize,
        diagnostics: Vec<lsp_types::Diagnostic>,
    },
    RequestResolveCodeAction {
        request_id: u64,
        raw_json: serde_json::Value,
    },
    RequestExecuteCommand {
        request_id: u64,
        command: String,
        arguments: Vec<serde_json::Value>,
    },
    RequestFormatting {
        request_id: u64,
        path: PathBuf,
        tab_size: u32,
        insert_spaces: bool,
        timeout_ms: u64,
    },
    RequestRangeFormatting {
        request_id: u64,
        path: PathBuf,
        start_line: usize,
        start_col_chars: usize,
        end_line: usize,
        end_col_chars: usize,
        tab_size: u32,
        insert_spaces: bool,
        timeout_ms: u64,
    },
    RequestOrganizeImports {
        request_id: u64,
        path: PathBuf,
    },
    CancelRequest {
        id: u64,
    },
    Shutdown {
        ack: mpsc::Sender<()>,
    },
}

#[derive(Debug, Clone)]
struct OpenDoc {
    uri: lsp_types::Uri,
    version: i32,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingRequestKind {
    Initialize,
    Definition,
    References,
    Implementation,
    TypeDefinition,
    WorkspaceSymbols,
    SignatureHelp,
    InlayHints,
    DocumentHighlight,
    SemanticTokensFull,
    CallHierarchyPrepare,
    CallHierarchyIncoming,
    CallHierarchyOutgoing,
    TypeHierarchyPrepare,
    TypeHierarchySupertypes,
    TypeHierarchySubtypes,
    Completion,
    Hover,
    PrepareRename,
    Rename,
    DocumentSymbols,
    CodeActions,
    CodeActionResolve,
    ExecuteCommand,
    Formatting,
    RangeFormatting,
    OrganizeImports,
    OrganizeImportsResolve,
    OrganizeImportsExecuteCommand,
    Shutdown,
}

pub struct LspClient {
    state_code: Arc<AtomicU8>,
    encoding_code: Arc<AtomicU8>,
    server_capabilities: Arc<OnceLock<lsp_types::ServerCapabilities>>,
    type_hierarchy_supported: Arc<AtomicBool>,
    semantic_tokens_legend: Arc<OnceLock<lumen_core::SemanticTokenLegend>>,
    next_request_id: Arc<AtomicU64>,
    cmd_tx: Option<mpsc::Sender<CoordMsg>>,
    child: Option<Child>,
    coord_thread: Option<JoinHandle<()>>,
    reader_thread: Option<JoinHandle<()>>,
    reader_done_rx: Option<mpsc::Receiver<()>>,
    max_completion_items: usize,
}

impl Default for LspClient {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for LspClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LspClient")
            .field("state", &self.state())
            .field("position_encoding", &self.position_encoding())
            .field("has_capabilities", &self.server_capabilities().is_some())
            .finish()
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl LspClient {
    pub fn new() -> Self {
        Self {
            state_code: Arc::new(AtomicU8::new(ClientState::Disconnected.to_u8())),
            encoding_code: Arc::new(AtomicU8::new(encoding_to_u8(PositionEncoding::Utf16))),
            server_capabilities: Arc::new(OnceLock::new()),
            type_hierarchy_supported: Arc::new(AtomicBool::new(false)),
            semantic_tokens_legend: Arc::new(OnceLock::new()),
            next_request_id: Arc::new(AtomicU64::new(2)),
            cmd_tx: None,
            child: None,
            coord_thread: None,
            reader_thread: None,
            reader_done_rx: None,
            max_completion_items: 100,
        }
    }

    pub fn set_max_completion_items(&mut self, max_items: usize) {
        self.max_completion_items = max_items;
    }

    pub fn trigger_chars(&self) -> &[String] {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.completion_provider.as_ref())
            .and_then(|provider| provider.trigger_characters.as_ref())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn rename_capabilities(&self) -> (bool, bool) {
        match self
            .server_capabilities
            .get()
            .and_then(|caps| caps.rename_provider.as_ref())
        {
            Some(lsp_types::OneOf::Left(true)) => (true, false),
            Some(lsp_types::OneOf::Right(opts)) => (true, opts.prepare_provider.unwrap_or(false)),
            _ => (false, false),
        }
    }

    pub fn supports_rename(&self) -> bool {
        self.rename_capabilities().0
    }

    pub fn supports_prepare_rename(&self) -> bool {
        self.rename_capabilities().1
    }

    pub fn supports_document_symbols(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.document_symbol_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_code_actions(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.code_action_provider.as_ref())
            .is_some_and(|p| match p {
                lsp_types::CodeActionProviderCapability::Simple(v) => *v,
                lsp_types::CodeActionProviderCapability::Options(_) => true,
            })
    }

    pub fn code_action_resolve_provider(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.code_action_provider.as_ref())
            .is_some_and(|p| match p {
                lsp_types::CodeActionProviderCapability::Options(opts) => {
                    opts.resolve_provider.unwrap_or(false)
                }
                _ => false,
            })
    }

    pub fn supports_formatting(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.document_formatting_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_execute_command(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.execute_command_provider.as_ref())
            .is_some()
    }

    pub fn supports_references(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.references_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_implementation(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.implementation_provider.as_ref())
            .is_some_and(|p| {
                !matches!(
                    p,
                    lsp_types::ImplementationProviderCapability::Simple(false)
                )
            })
    }

    pub fn supports_type_definition(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.type_definition_provider.as_ref())
            .is_some_and(|p| {
                !matches!(
                    p,
                    lsp_types::TypeDefinitionProviderCapability::Simple(false)
                )
            })
    }

    pub fn supports_workspace_symbols(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.workspace_symbol_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_signature_help(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.signature_help_provider.as_ref())
            .is_some()
    }

    pub fn signature_help_trigger_chars(&self) -> &[String] {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.signature_help_provider.as_ref())
            .and_then(|p| p.trigger_characters.as_ref())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn supports_inlay_hints(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.inlay_hint_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_document_highlight(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.document_highlight_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_semantic_tokens(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.semantic_tokens_provider.as_ref())
            .is_some()
    }

    pub fn semantic_tokens_legend(&self) -> Option<&lumen_core::SemanticTokenLegend> {
        self.semantic_tokens_legend.get()
    }

    pub fn supports_call_hierarchy(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.call_hierarchy_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::CallHierarchyServerCapability::Simple(false)))
    }

    pub fn supports_type_hierarchy(&self) -> bool {
        self.type_hierarchy_supported.load(Ordering::Acquire)
    }

    pub fn supports_range_formatting(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.document_range_formatting_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::OneOf::Left(false)))
    }

    pub fn supports_folding_range(&self) -> bool {
        self.server_capabilities
            .get()
            .and_then(|caps| caps.folding_range_provider.as_ref())
            .is_some_and(|p| !matches!(p, lsp_types::FoldingRangeProviderCapability::Simple(false)))
    }

    pub fn state(&self) -> ClientState {
        ClientState::from_u8(self.state_code.load(Ordering::Acquire))
    }

    pub fn position_encoding(&self) -> PositionEncoding {
        encoding_from_u8(self.encoding_code.load(Ordering::Acquire))
    }

    pub fn server_capabilities(&self) -> Option<&lsp_types::ServerCapabilities> {
        self.server_capabilities.get()
    }

    pub fn start<F>(
        &mut self,
        workspace_root: &Path,
        config: LspServerConfig,
        on_event: F,
    ) -> Result<(), LspError>
    where
        F: FnMut(LspEvent) + Send + 'static,
    {
        self.start_with_initialization_options(workspace_root, config, None, on_event)
    }

    pub fn start_with_initialization_options<F>(
        &mut self,
        workspace_root: &Path,
        config: LspServerConfig,
        initialization_options: Option<serde_json::Value>,
        on_event: F,
    ) -> Result<(), LspError>
    where
        F: FnMut(LspEvent) + Send + 'static,
    {
        self.shutdown();

        let _workspace_uri = path_to_uri(workspace_root)?;
        let (program, args) = resolve_program_for_spawn(
            &config.program,
            &config.args,
            cfg!(windows),
            std::env::var_os("PATH").as_deref(),
            std::env::var_os("PATHEXT").as_deref(),
        );
        let mut command = Command::new(&program);
        command
            .args(&args)
            .current_dir(workspace_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(WINDOWS_CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|err| {
            self.state_code
                .store(ClientState::Error.to_u8(), Ordering::Release);
            if err.kind() == io::ErrorKind::NotFound {
                LspError::not_found(&config.program)
            } else {
                LspError(format!(
                    "failed to spawn LSP server '{}': {err}",
                    config.program
                ))
            }
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            LspError("failed to capture LSP server stdin".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            LspError("failed to capture LSP server stdout".to_string())
        })?;

        self.child = Some(child);
        if let Err(err) = self.start_inner(
            workspace_root,
            stdout,
            stdin,
            initialization_options,
            on_event,
        ) {
            self.shutdown();
            return Err(err);
        }
        Ok(())
    }

    pub fn start_with_io<R, W, F>(
        &mut self,
        workspace_root: &Path,
        reader: R,
        writer: W,
        on_event: F,
    ) -> Result<(), LspError>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
        F: FnMut(LspEvent) + Send + 'static,
    {
        self.shutdown();
        self.start_inner(workspace_root, reader, writer, None, on_event)
    }

    fn start_inner<R, W, F>(
        &mut self,
        workspace_root: &Path,
        mut reader: R,
        writer: W,
        initialization_options: Option<serde_json::Value>,
        on_event: F,
    ) -> Result<(), LspError>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
        F: FnMut(LspEvent) + Send + 'static,
    {
        let workspace_uri = path_to_uri(workspace_root)?;
        let workspace_name = workspace_root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("workspace")
            .to_string();

        self.server_capabilities = Arc::new(OnceLock::new());
        self.type_hierarchy_supported
            .store(false, Ordering::Release);
        self.semantic_tokens_legend = Arc::new(OnceLock::new());
        self.encoding_code
            .store(encoding_to_u8(PositionEncoding::Utf16), Ordering::Release);
        self.next_request_id.store(2, Ordering::Release);
        self.state_code
            .store(ClientState::Initializing.to_u8(), Ordering::Release);

        let (cmd_tx, cmd_rx) = mpsc::channel::<CoordMsg>();
        let (reader_done_tx, reader_done_rx) = mpsc::channel::<()>();

        let reader_tx = cmd_tx.clone();
        let reader_handle = thread::Builder::new()
            .name("lumen-lsp-reader".to_string())
            .spawn(move || {
                run_reader(&mut reader, reader_tx);
                let _ = reader_done_tx.send(());
            })
            .map_err(|err| LspError(format!("failed to spawn lumen-lsp-reader thread: {err}")))?;

        let state_code = Arc::clone(&self.state_code);
        let encoding_code = Arc::clone(&self.encoding_code);
        let server_caps = Arc::clone(&self.server_capabilities);
        let type_hierarchy_supported = Arc::clone(&self.type_hierarchy_supported);
        let semantic_tokens_legend = Arc::clone(&self.semantic_tokens_legend);
        let next_req_id = Arc::clone(&self.next_request_id);
        let max_completion_items = self.max_completion_items;

        let coord_handle = thread::Builder::new()
            .name("lumen-lsp-coord".to_string())
            .spawn(move || {
                run_coordinator(
                    workspace_uri,
                    workspace_name,
                    writer,
                    cmd_rx,
                    state_code,
                    encoding_code,
                    server_caps,
                    type_hierarchy_supported,
                    semantic_tokens_legend,
                    next_req_id,
                    max_completion_items,
                    initialization_options,
                    on_event,
                );
            })
            .map_err(|err| LspError(format!("failed to spawn lumen-lsp-coord thread: {err}")))?;

        self.cmd_tx = Some(cmd_tx);
        self.reader_thread = Some(reader_handle);
        self.coord_thread = Some(coord_handle);
        self.reader_done_rx = Some(reader_done_rx);

        Ok(())
    }

    pub fn did_open(&mut self, path: &Path, language_id: &str, text: &str) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(CoordMsg::DidOpen {
                path: path.to_path_buf(),
                language_id: language_id.to_string(),
                text: text.to_string(),
            });
        }
    }

    pub fn did_change(&mut self, path: &Path, text: &str) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(CoordMsg::DidChange {
                path: path.to_path_buf(),
                text: text.to_string(),
            });
        }
    }

    pub fn did_save(&mut self, path: &Path, text: Option<&str>) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(CoordMsg::DidSave {
                path: path.to_path_buf(),
                text: text.map(str::to_string),
            });
        }
    }

    pub fn did_close(&mut self, path: &Path) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(CoordMsg::DidClose {
                path: path.to_path_buf(),
            });
        }
    }

    pub fn request_definition(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestDefinition {
                request_id,
                path: path.to_path_buf(),
                line,
                col_chars,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_completion(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestCompletion {
                request_id,
                path: path.to_path_buf(),
                line,
                col_chars,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_hover(&mut self, path: &Path, line: usize, col_chars: usize) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestHover {
                request_id,
                path: path.to_path_buf(),
                line,
                col_chars,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_prepare_rename(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestPrepareRename {
                request_id,
                path: path.to_path_buf(),
                line,
                col_chars,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_rename(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
        new_name: &str,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestRename {
                request_id,
                path: path.to_path_buf(),
                line,
                col_chars,
                new_name: new_name.to_string(),
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_document_symbols(&mut self, path: &Path) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestDocumentSymbols {
                request_id,
                path: path.to_path_buf(),
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_code_actions(
        &mut self,
        path: &Path,
        start_line: usize,
        start_col_chars: usize,
        end_line: usize,
        end_col_chars: usize,
        diagnostics: Vec<lsp_types::Diagnostic>,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestCodeActions {
                request_id,
                path: path.to_path_buf(),
                start_line,
                start_col_chars,
                end_line,
                end_col_chars,
                diagnostics,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_resolve_code_action(&mut self, raw_json: serde_json::Value) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestResolveCodeAction {
                request_id,
                raw_json,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_execute_command(
        &mut self,
        command: &str,
        arguments: Vec<serde_json::Value>,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestExecuteCommand {
                request_id,
                command: command.to_string(),
                arguments,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    pub fn request_formatting(
        &mut self,
        path: &Path,
        tab_size: u32,
        insert_spaces: bool,
        timeout_ms: u64,
    ) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx
            .send(CoordMsg::RequestFormatting {
                request_id,
                path: path.to_path_buf(),
                tab_size,
                insert_spaces,
                timeout_ms,
            })
            .is_err()
        {
            return None;
        }
        Some(request_id)
    }

    fn send_ready_msg(&mut self, build: impl FnOnce(u64) -> CoordMsg) -> Option<u64> {
        if self.state() != ClientState::Ready {
            return None;
        }
        let tx = self.cmd_tx.as_ref()?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if tx.send(build(request_id)).is_err() {
            return None;
        }
        Some(request_id)
    }

    pub fn request_references(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        self.request_references_ex(path, line, col_chars, true)
    }

    pub fn request_references_ex(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
        include_declaration: bool,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestReferences {
            request_id,
            path,
            line,
            col_chars,
            include_declaration,
        })
    }

    pub fn request_implementation(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestImplementation {
            request_id,
            path,
            line,
            col_chars,
        })
    }

    pub fn request_type_definition(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestTypeDefinition {
            request_id,
            path,
            line,
            col_chars,
        })
    }

    pub fn request_workspace_symbols(&mut self, query: &str) -> Option<u64> {
        let query = query.to_string();
        self.send_ready_msg(|request_id| CoordMsg::RequestWorkspaceSymbols { request_id, query })
    }

    pub fn request_signature_help(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        self.request_signature_help_with_trigger(path, line, col_chars, None)
    }

    pub fn request_signature_help_with_trigger(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
        trigger_char: Option<&str>,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        let trigger_char = trigger_char.map(str::to_string);
        self.send_ready_msg(|request_id| CoordMsg::RequestSignatureHelp {
            request_id,
            path,
            line,
            col_chars,
            trigger_char,
        })
    }

    pub fn request_inlay_hints(
        &mut self,
        path: &Path,
        start_line: usize,
        end_line: usize,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestInlayHints {
            request_id,
            path,
            start_line,
            end_line,
        })
    }

    pub fn request_document_highlight(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestDocumentHighlight {
            request_id,
            path,
            line,
            col_chars,
        })
    }

    pub fn request_semantic_tokens_full(&mut self, path: &Path) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestSemanticTokensFull { request_id, path })
    }

    pub fn request_call_hierarchy(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestCallHierarchy {
            request_id,
            path,
            line,
            col_chars,
        })
    }

    pub fn request_call_hierarchy_incoming(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let path = item.target.path.clone();
        let selection_line = item.selection_line;
        let selection_col_utf16 = item.selection_col_utf16;
        self.send_ready_msg(|request_id| CoordMsg::RequestCallHierarchyIncoming {
            request_id,
            path,
            selection_line,
            selection_col_utf16,
        })
    }

    pub fn request_call_hierarchy_outgoing(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let path = item.target.path.clone();
        let selection_line = item.selection_line;
        let selection_col_utf16 = item.selection_col_utf16;
        self.send_ready_msg(|request_id| CoordMsg::RequestCallHierarchyOutgoing {
            request_id,
            path,
            selection_line,
            selection_col_utf16,
        })
    }

    pub fn request_type_hierarchy(
        &mut self,
        path: &Path,
        line: usize,
        col_chars: usize,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestTypeHierarchy {
            request_id,
            path,
            line,
            col_chars,
        })
    }

    pub fn request_type_hierarchy_supertypes(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let path = item.target.path.clone();
        let selection_line = item.selection_line;
        let selection_col_utf16 = item.selection_col_utf16;
        self.send_ready_msg(|request_id| CoordMsg::RequestTypeHierarchySupertypes {
            request_id,
            path,
            selection_line,
            selection_col_utf16,
        })
    }

    pub fn request_type_hierarchy_subtypes(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let path = item.target.path.clone();
        let selection_line = item.selection_line;
        let selection_col_utf16 = item.selection_col_utf16;
        self.send_ready_msg(|request_id| CoordMsg::RequestTypeHierarchySubtypes {
            request_id,
            path,
            selection_line,
            selection_col_utf16,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request_range_formatting(
        &mut self,
        path: &Path,
        start_line: usize,
        start_col_chars: usize,
        end_line: usize,
        end_col_chars: usize,
        tab_size: u32,
        insert_spaces: bool,
        timeout_ms: u64,
    ) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestRangeFormatting {
            request_id,
            path,
            start_line,
            start_col_chars,
            end_line,
            end_col_chars,
            tab_size,
            insert_spaces,
            timeout_ms,
        })
    }

    pub fn request_organize_imports(&mut self, path: &Path) -> Option<u64> {
        let path = path.to_path_buf();
        self.send_ready_msg(|request_id| CoordMsg::RequestOrganizeImports { request_id, path })
    }

    pub fn cancel_request(&mut self, id: u64) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(CoordMsg::CancelRequest { id });
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let (ack_tx, ack_rx) = mpsc::channel::<()>();
            if tx.send(CoordMsg::Shutdown { ack: ack_tx }).is_ok() {
                let _ = ack_rx.recv_timeout(SHUTDOWN_RESPONSE_TIMEOUT + Duration::from_millis(250));
            }
        }

        let had_child = self.child.is_some();
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + CHILD_EXIT_TIMEOUT;
            let mut exited = false;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => {
                        exited = true;
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
            if !exited {
                let _ = child.kill();
                let _ = child.wait();
            }
        }

        if let Some(handle) = self.coord_thread.take() {
            let _ = handle.join();
        }

        if let Some(handle) = self.reader_thread.take() {
            let done_rx = self.reader_done_rx.take();
            if had_child {
                let _ = handle.join();
            } else if let Some(rx) = done_rx
                && rx.recv_timeout(Duration::from_millis(200)).is_ok()
            {
                let _ = handle.join();
            }
        } else {
            self.reader_done_rx = None;
        }

        self.server_capabilities = Arc::new(OnceLock::new());
        self.type_hierarchy_supported
            .store(false, Ordering::Release);
        self.semantic_tokens_legend = Arc::new(OnceLock::new());
        self.encoding_code
            .store(encoding_to_u8(PositionEncoding::Utf16), Ordering::Release);
        self.state_code
            .store(ClientState::Disconnected.to_u8(), Ordering::Release);
    }
}

fn run_reader<R: Read>(reader: &mut R, tx: mpsc::Sender<CoordMsg>) {
    let mut buffered = std::io::BufReader::new(reader);
    loop {
        match transport::read_message_buffered(&mut buffered) {
            Ok(Some(bytes)) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(val) => {
                    if tx.send(CoordMsg::Incoming(val)).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(CoordMsg::ReaderClosed(Some(format!(
                        "invalid JSON from LSP server: {err}"
                    ))));
                    break;
                }
            },
            Ok(None) => {
                let _ = tx.send(CoordMsg::ReaderClosed(None));
                break;
            }
            Err(err) => {
                let _ = tx.send(CoordMsg::ReaderClosed(Some(format!(
                    "LSP transport read error: {err}"
                ))));
                break;
            }
        }
    }
}

struct CoordContext<W: Write, F: FnMut(LspEvent)> {
    writer: Option<W>,
    docs: HashMap<PathBuf, OpenDoc>,
    pending_changes: HashMap<PathBuf, Instant>,
    pending_requests: HashMap<u64, PendingRequestKind>,
    pending_formatting: HashMap<u64, Instant>,
    pending_paths: HashMap<u64, PathBuf>,
    pending_organize_resolve: HashMap<u64, (u64, PathBuf)>,
    pending_organize_execute: HashMap<u64, (u64, PathBuf)>,
    call_hierarchy_cache: BoundedHierarchyCache<lsp_types::CallHierarchyItem>,
    type_hierarchy_cache: BoundedHierarchyCache<lsp_types::TypeHierarchyItem>,
    deferred_cmds: Vec<CoordMsg>,
    state_code: Arc<AtomicU8>,
    encoding_code: Arc<AtomicU8>,
    server_caps: Arc<OnceLock<lsp_types::ServerCapabilities>>,
    type_hierarchy_supported: Arc<AtomicBool>,
    semantic_tokens_legend: Arc<OnceLock<lumen_core::SemanticTokenLegend>>,
    next_req_id: Arc<AtomicU64>,
    max_completion_items: usize,
    on_event: F,
    initialized: bool,
    encoding: PositionEncoding,
}

impl<W: Write, F: FnMut(LspEvent)> CoordContext<W, F> {
    fn set_state(&self, state: ClientState) {
        self.state_code.store(state.to_u8(), Ordering::Release);
    }

    fn emit(&mut self, event: LspEvent) {
        (self.on_event)(event);
    }

    fn send_serialized<T: serde::Serialize>(&mut self, payload: &T) -> io::Result<()> {
        let Some(writer) = self.writer.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "LSP writer already closed",
            ));
        };
        let bytes = serde_json::to_vec(payload)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        transport::write_message(writer, &bytes)
    }

    fn send_request<P: serde::Serialize>(
        &mut self,
        id: u64,
        method: &str,
        params: P,
        kind: PendingRequestKind,
    ) {
        #[derive(serde::Serialize)]
        struct RpcRequest<'a, P> {
            jsonrpc: &'static str,
            id: u64,
            method: &'a str,
            params: P,
        }
        let payload = RpcRequest {
            jsonrpc: "2.0",
            id,
            method,
            params,
        };
        if self.send_serialized(&payload).is_ok() {
            self.pending_requests.insert(id, kind);
        }
    }

    fn send_notification<P: serde::Serialize>(&mut self, method: &str, params: P) {
        #[derive(serde::Serialize)]
        struct RpcNotification<'a, P> {
            jsonrpc: &'static str,
            method: &'a str,
            params: P,
        }
        let payload = RpcNotification {
            jsonrpc: "2.0",
            method,
            params,
        };
        let _ = self.send_serialized(&payload);
    }

    fn send_response(&mut self, id: serde_json::Value, result: serde_json::Value) {
        #[derive(serde::Serialize)]
        struct RpcResponse {
            jsonrpc: &'static str,
            id: serde_json::Value,
            result: serde_json::Value,
        }
        let payload = RpcResponse {
            jsonrpc: "2.0",
            id,
            result,
        };
        let _ = self.send_serialized(&payload);
    }

    fn flush_pending_for_path(&mut self, norm_path: &Path) {
        if self.pending_changes.remove(norm_path).is_some()
            && let Some(doc) = self.docs.get_mut(norm_path)
        {
            doc.version = doc.version.saturating_add(1);
            #[derive(serde::Serialize)]
            #[serde(rename_all = "camelCase")]
            struct VersionedDocId<'a> {
                uri: &'a lsp_types::Uri,
                version: i32,
            }
            #[derive(serde::Serialize)]
            struct FullChange<'a> {
                text: &'a str,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "camelCase")]
            struct BorrowedDidChangeParams<'a> {
                text_document: VersionedDocId<'a>,
                content_changes: [FullChange<'a>; 1],
            }
            #[derive(serde::Serialize)]
            struct BorrowedNotification<'a, P> {
                jsonrpc: &'static str,
                method: &'a str,
                params: P,
            }
            let payload = BorrowedNotification {
                jsonrpc: "2.0",
                method: "textDocument/didChange",
                params: BorrowedDidChangeParams {
                    text_document: VersionedDocId {
                        uri: &doc.uri,
                        version: doc.version,
                    },
                    content_changes: [FullChange { text: &doc.text }],
                },
            };
            if let Some(writer) = self.writer.as_mut()
                && let Ok(bytes) = serde_json::to_vec(&payload)
            {
                let _ = transport::write_message(writer, &bytes);
            }
        }
    }

    fn flush_expired_changes(&mut self, now: Instant) {
        let expired: Vec<PathBuf> = self
            .pending_changes
            .iter()
            .filter_map(|(path, deadline)| {
                if *deadline <= now {
                    Some(path.clone())
                } else {
                    None
                }
            })
            .collect();
        for path in expired {
            self.flush_pending_for_path(&path);
        }
    }

    fn flush_expired_formatting(&mut self, now: Instant) {
        let expired: Vec<u64> = self
            .pending_formatting
            .iter()
            .filter_map(|(id, deadline)| (*deadline <= now).then_some(*id))
            .collect();
        for id in expired {
            self.pending_formatting.remove(&id);
            self.pending_requests.remove(&id);
            self.pending_paths.remove(&id);
            self.emit(LspEvent::FormatResult {
                request_id: id,
                edits: Vec::new(),
                timed_out: true,
                error: None,
            });
        }
    }

    fn ensure_doc_loaded(&mut self, norm: &Path) -> bool {
        if self.docs.contains_key(norm) {
            return true;
        }
        let Ok(uri) = path_to_uri(norm) else {
            return false;
        };
        let text = std::fs::read_to_string(norm).unwrap_or_default();
        let language_id = infer_language_id(norm).to_string();
        self.docs.insert(
            norm.to_path_buf(),
            OpenDoc {
                uri: uri.clone(),
                version: 1,
                text: text.clone(),
            },
        );
        let open_params = lsp_types::DidOpenTextDocumentParams {
            text_document: lsp_types::TextDocumentItem {
                uri,
                language_id,
                version: 1,
                text,
            },
        };
        self.send_notification("textDocument/didOpen", open_params);
        true
    }

    fn handle_doc_command(&mut self, msg: CoordMsg) {
        match msg {
            CoordMsg::DidOpen {
                path,
                language_id,
                text,
            } => {
                let norm = normalize_path(&path);
                self.pending_changes.remove(&norm);
                let Ok(uri) = path_to_uri(&norm) else {
                    return;
                };
                let version = 1;
                self.docs.insert(
                    norm,
                    OpenDoc {
                        uri: uri.clone(),
                        version,
                        text: text.clone(),
                    },
                );
                let params = lsp_types::DidOpenTextDocumentParams {
                    text_document: lsp_types::TextDocumentItem {
                        uri,
                        language_id,
                        version,
                        text,
                    },
                };
                self.send_notification("textDocument/didOpen", params);
            }
            CoordMsg::DidChange { path, text } => {
                let norm = normalize_path(&path);
                if let Some(doc) = self.docs.get_mut(&norm) {
                    doc.text = text;
                    self.pending_changes
                        .insert(norm, Instant::now() + DID_CHANGE_DEBOUNCE);
                } else if let Ok(uri) = path_to_uri(&norm) {
                    let language_id = infer_language_id(&norm).to_string();
                    self.docs.insert(
                        norm.clone(),
                        OpenDoc {
                            uri: uri.clone(),
                            version: 1,
                            text: text.clone(),
                        },
                    );
                    let params = lsp_types::DidOpenTextDocumentParams {
                        text_document: lsp_types::TextDocumentItem {
                            uri,
                            language_id,
                            version: 1,
                            text,
                        },
                    };
                    self.send_notification("textDocument/didOpen", params);
                }
            }
            CoordMsg::DidSave { path, text } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if let Some(new_text) = &text
                    && let Some(doc) = self.docs.get_mut(&norm)
                    && doc.text != *new_text
                {
                    doc.text = new_text.clone();
                }
                let uri = match self.docs.get(&norm) {
                    Some(doc) => doc.uri.clone(),
                    None => match path_to_uri(&norm) {
                        Ok(u) => u,
                        Err(_) => return,
                    },
                };
                let params = lsp_types::DidSaveTextDocumentParams {
                    text_document: lsp_types::TextDocumentIdentifier { uri },
                    text,
                };
                self.send_notification("textDocument/didSave", params);
            }
            CoordMsg::DidClose { path } => {
                let norm = normalize_path(&path);
                self.pending_changes.remove(&norm);
                self.call_hierarchy_cache.remove_path(&norm);
                self.type_hierarchy_cache.remove_path(&norm);
                let uri = match self.docs.remove(&norm) {
                    Some(doc) => doc.uri,
                    None => match path_to_uri(&norm) {
                        Ok(u) => u,
                        Err(_) => return,
                    },
                };
                let params = lsp_types::DidCloseTextDocumentParams {
                    text_document: lsp_types::TextDocumentIdentifier { uri },
                };
                self.send_notification("textDocument/didClose", params);
            }
            CoordMsg::RequestDefinition {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);

                if !self.docs.contains_key(&norm) {
                    let Ok(uri) = path_to_uri(&norm) else {
                        self.emit(LspEvent::DefinitionResult {
                            request_id,
                            target: None,
                        });
                        return;
                    };
                    let text = std::fs::read_to_string(&norm).unwrap_or_default();
                    let language_id = infer_language_id(&norm).to_string();
                    self.docs.insert(
                        norm.clone(),
                        OpenDoc {
                            uri: uri.clone(),
                            version: 1,
                            text: text.clone(),
                        },
                    );
                    let open_params = lsp_types::DidOpenTextDocumentParams {
                        text_document: lsp_types::TextDocumentItem {
                            uri,
                            language_id,
                            version: 1,
                            text,
                        },
                    };
                    self.send_notification("textDocument/didOpen", open_params);
                }

                let Some(doc) = self.docs.get(&norm) else {
                    self.emit(LspEvent::DefinitionResult {
                        request_id,
                        target: None,
                    });
                    return;
                };

                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };

                let params = lsp_types::GotoDefinitionParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/definition",
                    params,
                    PendingRequestKind::Definition,
                );
            }
            CoordMsg::RequestCompletion {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::CompletionResult {
                        request_id,
                        items: Vec::new(),
                        is_incomplete: false,
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::CompletionParams {
                    text_document_position: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                    context: Some(lsp_types::CompletionContext {
                        trigger_kind: lsp_types::CompletionTriggerKind::INVOKED,
                        trigger_character: None,
                    }),
                };
                self.send_request(
                    request_id,
                    "textDocument/completion",
                    params,
                    PendingRequestKind::Completion,
                );
            }
            CoordMsg::RequestHover {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::HoverResult {
                        request_id,
                        info: None,
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::HoverParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/hover",
                    params,
                    PendingRequestKind::Hover,
                );
            }
            CoordMsg::RequestPrepareRename {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::PrepareRenameResult {
                        request_id,
                        range: None,
                        placeholder: None,
                        error: Some("failed to load document for rename".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::TextDocumentPositionParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    position: lsp_types::Position {
                        line: line as u32,
                        character,
                    },
                };
                self.send_request(
                    request_id,
                    "textDocument/prepareRename",
                    params,
                    PendingRequestKind::PrepareRename,
                );
            }
            CoordMsg::RequestRename {
                request_id,
                path,
                line,
                col_chars,
                new_name,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::RenameResult {
                        request_id,
                        edits_by_path: Vec::new(),
                        unsupported_ops: Vec::new(),
                        error: Some("failed to load document for rename".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::RenameParams {
                    text_document_position: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    new_name,
                    work_done_progress_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/rename",
                    params,
                    PendingRequestKind::Rename,
                );
            }
            CoordMsg::RequestDocumentSymbols { request_id, path } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::DocumentSymbolsResult {
                        request_id,
                        symbols: Vec::new(),
                        error: Some("failed to load document for symbols".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let params = lsp_types::DocumentSymbolParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/documentSymbol",
                    params,
                    PendingRequestKind::DocumentSymbols,
                );
            }
            CoordMsg::RequestCodeActions {
                request_id,
                path,
                start_line,
                start_col_chars,
                end_line,
                end_col_chars,
                diagnostics,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::CodeActionsResult {
                        request_id,
                        actions: Vec::new(),
                        error: Some("failed to load document for code actions".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let start_line_str = protocol::line_at(&doc.text, start_line).unwrap_or("");
                let end_line_str = protocol::line_at(&doc.text, end_line).unwrap_or("");
                let start_char =
                    char_col_to_lsp_col(start_line_str, start_col_chars, self.encoding);
                let end_char = char_col_to_lsp_col(end_line_str, end_col_chars, self.encoding);
                let params = lsp_types::CodeActionParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    range: lsp_types::Range::new(
                        lsp_types::Position::new(start_line as u32, start_char),
                        lsp_types::Position::new(end_line as u32, end_char),
                    ),
                    context: lsp_types::CodeActionContext {
                        diagnostics,
                        only: None,
                        trigger_kind: Some(lsp_types::CodeActionTriggerKind::INVOKED),
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/codeAction",
                    params,
                    PendingRequestKind::CodeActions,
                );
            }
            CoordMsg::RequestResolveCodeAction {
                request_id,
                raw_json,
            } => {
                self.send_request(
                    request_id,
                    "codeAction/resolve",
                    raw_json,
                    PendingRequestKind::CodeActionResolve,
                );
            }
            CoordMsg::RequestExecuteCommand {
                request_id,
                command,
                arguments,
            } => {
                let params = lsp_types::ExecuteCommandParams {
                    command,
                    arguments,
                    work_done_progress_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "workspace/executeCommand",
                    params,
                    PendingRequestKind::ExecuteCommand,
                );
            }
            CoordMsg::RequestFormatting {
                request_id,
                path,
                tab_size,
                insert_spaces,
                timeout_ms,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::FormatResult {
                        request_id,
                        edits: Vec::new(),
                        timed_out: false,
                        error: Some("failed to load document for formatting".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let params = lsp_types::DocumentFormattingParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    options: lsp_types::FormattingOptions {
                        tab_size,
                        insert_spaces,
                        properties: Default::default(),
                        trim_trailing_whitespace: Some(true),
                        insert_final_newline: None,
                        trim_final_newlines: None,
                    },
                    work_done_progress_params: Default::default(),
                };
                self.pending_paths.insert(request_id, norm);
                self.send_request(
                    request_id,
                    "textDocument/formatting",
                    params,
                    PendingRequestKind::Formatting,
                );
                if self.pending_requests.contains_key(&request_id) {
                    self.pending_formatting.insert(
                        request_id,
                        Instant::now() + Duration::from_millis(timeout_ms),
                    );
                } else {
                    self.pending_paths.remove(&request_id);
                }
            }
            CoordMsg::RequestRangeFormatting {
                request_id,
                path,
                start_line,
                start_col_chars,
                end_line,
                end_col_chars,
                tab_size,
                insert_spaces,
                timeout_ms,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::FormatResult {
                        request_id,
                        edits: Vec::new(),
                        timed_out: false,
                        error: Some("failed to load document for range formatting".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let start_line_str = protocol::line_at(&doc.text, start_line).unwrap_or("");
                let end_line_str = protocol::line_at(&doc.text, end_line).unwrap_or("");
                let start_char =
                    char_col_to_lsp_col(start_line_str, start_col_chars, self.encoding);
                let end_char = char_col_to_lsp_col(end_line_str, end_col_chars, self.encoding);
                let params = lsp_types::DocumentRangeFormattingParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    range: lsp_types::Range::new(
                        lsp_types::Position::new(start_line as u32, start_char),
                        lsp_types::Position::new(end_line as u32, end_char),
                    ),
                    options: lsp_types::FormattingOptions {
                        tab_size,
                        insert_spaces,
                        properties: Default::default(),
                        trim_trailing_whitespace: Some(true),
                        insert_final_newline: None,
                        trim_final_newlines: None,
                    },
                    work_done_progress_params: Default::default(),
                };
                self.pending_paths.insert(request_id, norm);
                self.send_request(
                    request_id,
                    "textDocument/rangeFormatting",
                    params,
                    PendingRequestKind::RangeFormatting,
                );
                if self.pending_requests.contains_key(&request_id) {
                    self.pending_formatting.insert(
                        request_id,
                        Instant::now() + Duration::from_millis(timeout_ms),
                    );
                } else {
                    self.pending_paths.remove(&request_id);
                }
            }
            CoordMsg::RequestReferences {
                request_id,
                path,
                line,
                col_chars,
                include_declaration,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::ReferencesResult {
                        request_id,
                        targets: Vec::new(),
                        error: Some("failed to load document for references".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::ReferenceParams {
                    text_document_position: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                    context: lsp_types::ReferenceContext {
                        include_declaration,
                    },
                };
                self.send_request(
                    request_id,
                    "textDocument/references",
                    params,
                    PendingRequestKind::References,
                );
            }
            CoordMsg::RequestImplementation {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::ImplementationResult {
                        request_id,
                        targets: Vec::new(),
                        error: Some("failed to load document for implementation".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::GotoDefinitionParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/implementation",
                    params,
                    PendingRequestKind::Implementation,
                );
            }
            CoordMsg::RequestTypeDefinition {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::TypeDefinitionResult {
                        request_id,
                        targets: Vec::new(),
                        error: Some("failed to load document for typeDefinition".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::GotoDefinitionParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/typeDefinition",
                    params,
                    PendingRequestKind::TypeDefinition,
                );
            }
            CoordMsg::RequestWorkspaceSymbols { request_id, query } => {
                let params = lsp_types::WorkspaceSymbolParams {
                    query,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "workspace/symbol",
                    params,
                    PendingRequestKind::WorkspaceSymbols,
                );
            }
            CoordMsg::RequestSignatureHelp {
                request_id,
                path,
                line,
                col_chars,
                trigger_char,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::SignatureHelpResult {
                        request_id,
                        info: None,
                        error: Some("failed to load document for signatureHelp".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let context = trigger_char.map(|ch| lsp_types::SignatureHelpContext {
                    trigger_kind: lsp_types::SignatureHelpTriggerKind::TRIGGER_CHARACTER,
                    trigger_character: Some(ch),
                    is_retrigger: false,
                    active_signature_help: None,
                });
                let params = lsp_types::SignatureHelpParams {
                    context,
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/signatureHelp",
                    params,
                    PendingRequestKind::SignatureHelp,
                );
            }
            CoordMsg::RequestInlayHints {
                request_id,
                path,
                start_line,
                end_line,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::InlayHintsResult {
                        request_id,
                        path: norm,
                        hints: Vec::new(),
                        error: Some("failed to load document for inlayHint".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let end_char = protocol::line_at(&doc.text, end_line)
                    .map(|l| char_col_to_lsp_col(l, usize::MAX, self.encoding))
                    .unwrap_or(0);
                let params = lsp_types::InlayHintParams {
                    work_done_progress_params: Default::default(),
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    range: lsp_types::Range::new(
                        lsp_types::Position::new(start_line as u32, 0),
                        lsp_types::Position::new(end_line as u32, end_char),
                    ),
                };
                self.pending_paths.insert(request_id, norm);
                self.send_request(
                    request_id,
                    "textDocument/inlayHint",
                    params,
                    PendingRequestKind::InlayHints,
                );
            }
            CoordMsg::RequestDocumentHighlight {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::DocumentHighlightResult {
                        request_id,
                        path: norm,
                        highlights: Vec::new(),
                        error: Some("failed to load document for documentHighlight".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::DocumentHighlightParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.pending_paths.insert(request_id, norm);
                self.send_request(
                    request_id,
                    "textDocument/documentHighlight",
                    params,
                    PendingRequestKind::DocumentHighlight,
                );
            }
            CoordMsg::RequestSemanticTokensFull { request_id, path } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::SemanticTokensResult {
                        request_id,
                        path: norm,
                        data: Vec::new(),
                        result_id: None,
                        error: Some("failed to load document for semanticTokens".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let params = lsp_types::SemanticTokensParams {
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                };
                self.pending_paths.insert(request_id, norm);
                self.send_request(
                    request_id,
                    "textDocument/semanticTokens/full",
                    params,
                    PendingRequestKind::SemanticTokensFull,
                );
            }
            CoordMsg::RequestCallHierarchy {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::CallHierarchyResult {
                        request_id,
                        items: Vec::new(),
                        error: Some("failed to load document for callHierarchy".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::CallHierarchyPrepareParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/prepareCallHierarchy",
                    params,
                    PendingRequestKind::CallHierarchyPrepare,
                );
            }
            CoordMsg::RequestCallHierarchyIncoming {
                request_id,
                path,
                selection_line,
                selection_col_utf16,
            } => {
                let norm = normalize_path(&path);
                let Some(item) = self
                    .call_hierarchy_cache
                    .get(&(norm, selection_line, selection_col_utf16))
                    .cloned()
                else {
                    self.emit(LspEvent::CallHierarchyResult {
                        request_id,
                        items: Vec::new(),
                        error: Some("call hierarchy item not prepared".to_string()),
                    });
                    return;
                };
                let params = lsp_types::CallHierarchyIncomingCallsParams {
                    item,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "callHierarchy/incomingCalls",
                    params,
                    PendingRequestKind::CallHierarchyIncoming,
                );
            }
            CoordMsg::RequestCallHierarchyOutgoing {
                request_id,
                path,
                selection_line,
                selection_col_utf16,
            } => {
                let norm = normalize_path(&path);
                let Some(item) = self
                    .call_hierarchy_cache
                    .get(&(norm, selection_line, selection_col_utf16))
                    .cloned()
                else {
                    self.emit(LspEvent::CallHierarchyResult {
                        request_id,
                        items: Vec::new(),
                        error: Some("call hierarchy item not prepared".to_string()),
                    });
                    return;
                };
                let params = lsp_types::CallHierarchyOutgoingCallsParams {
                    item,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "callHierarchy/outgoingCalls",
                    params,
                    PendingRequestKind::CallHierarchyOutgoing,
                );
            }
            CoordMsg::RequestTypeHierarchy {
                request_id,
                path,
                line,
                col_chars,
            } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::TypeHierarchyResult {
                        request_id,
                        items: Vec::new(),
                        error: Some("failed to load document for typeHierarchy".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let character = match protocol::line_at(&doc.text, line) {
                    Some(line_str) => char_col_to_lsp_col(line_str, col_chars, self.encoding),
                    None => col_chars as u32,
                };
                let params = lsp_types::TypeHierarchyPrepareParams {
                    text_document_position_params: lsp_types::TextDocumentPositionParams {
                        text_document: lsp_types::TextDocumentIdentifier {
                            uri: doc.uri.clone(),
                        },
                        position: lsp_types::Position {
                            line: line as u32,
                            character,
                        },
                    },
                    work_done_progress_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "textDocument/prepareTypeHierarchy",
                    params,
                    PendingRequestKind::TypeHierarchyPrepare,
                );
            }
            CoordMsg::RequestTypeHierarchySupertypes {
                request_id,
                path,
                selection_line,
                selection_col_utf16,
            } => {
                let norm = normalize_path(&path);
                let Some(item) = self
                    .type_hierarchy_cache
                    .get(&(norm, selection_line, selection_col_utf16))
                    .cloned()
                else {
                    self.emit(LspEvent::TypeHierarchyResult {
                        request_id,
                        items: Vec::new(),
                        error: Some("type hierarchy item not prepared".to_string()),
                    });
                    return;
                };
                let params = lsp_types::TypeHierarchySupertypesParams {
                    item,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "typeHierarchy/supertypes",
                    params,
                    PendingRequestKind::TypeHierarchySupertypes,
                );
            }
            CoordMsg::RequestTypeHierarchySubtypes {
                request_id,
                path,
                selection_line,
                selection_col_utf16,
            } => {
                let norm = normalize_path(&path);
                let Some(item) = self
                    .type_hierarchy_cache
                    .get(&(norm, selection_line, selection_col_utf16))
                    .cloned()
                else {
                    self.emit(LspEvent::TypeHierarchyResult {
                        request_id,
                        items: Vec::new(),
                        error: Some("type hierarchy item not prepared".to_string()),
                    });
                    return;
                };
                let params = lsp_types::TypeHierarchySubtypesParams {
                    item,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.send_request(
                    request_id,
                    "typeHierarchy/subtypes",
                    params,
                    PendingRequestKind::TypeHierarchySubtypes,
                );
            }
            CoordMsg::RequestOrganizeImports { request_id, path } => {
                let norm = normalize_path(&path);
                self.flush_pending_for_path(&norm);
                if !self.ensure_doc_loaded(&norm) {
                    self.emit(LspEvent::OrganizeImportsResult {
                        request_id,
                        edits: Vec::new(),
                        error: Some("failed to load document for organizeImports".to_string()),
                    });
                    return;
                }
                let Some(doc) = self.docs.get(&norm) else {
                    return;
                };
                let last_line = doc.text.split('\n').count().saturating_sub(1);
                let last_char = protocol::line_at(&doc.text, last_line)
                    .map(|l| char_col_to_lsp_col(l, usize::MAX, self.encoding))
                    .unwrap_or(0);
                let params = lsp_types::CodeActionParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: doc.uri.clone(),
                    },
                    range: lsp_types::Range::new(
                        lsp_types::Position::new(0, 0),
                        lsp_types::Position::new(last_line as u32, last_char),
                    ),
                    context: lsp_types::CodeActionContext {
                        diagnostics: Vec::new(),
                        only: Some(vec![lsp_types::CodeActionKind::SOURCE_ORGANIZE_IMPORTS]),
                        trigger_kind: Some(lsp_types::CodeActionTriggerKind::INVOKED),
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                };
                self.pending_paths.insert(request_id, norm);
                self.send_request(
                    request_id,
                    "textDocument/codeAction",
                    params,
                    PendingRequestKind::OrganizeImports,
                );
            }
            CoordMsg::CancelRequest { id } => {
                let payload = crate::features::cancel_request_notification(id);
                let _ = self.send_serialized(&payload);
                self.pending_requests.remove(&id);
                self.pending_paths.remove(&id);
                self.pending_formatting.remove(&id);
                let child_ids: Vec<u64> =
                    self.pending_organize_resolve
                        .iter()
                        .filter_map(|(&req_id, (orig_id, _))| (*orig_id == id).then_some(req_id))
                        .chain(self.pending_organize_execute.iter().filter_map(
                            |(&req_id, (orig_id, _))| (*orig_id == id).then_some(req_id),
                        ))
                        .collect();
                for cid in child_ids {
                    self.pending_organize_resolve.remove(&cid);
                    self.pending_organize_execute.remove(&cid);
                    self.pending_requests.remove(&cid);
                }
            }
            _ => {}
        }
    }

    fn handle_server_request(&mut self, val: &serde_json::Value, method_name: &str) {
        let id_val = val.get("id").cloned().unwrap_or(serde_json::Value::Null);
        let reply = match method_name {
            "workspace/configuration" => {
                let count = val
                    .get("params")
                    .and_then(|p| p.get("items"))
                    .and_then(|items| items.as_array())
                    .map(|arr| arr.len().max(1))
                    .unwrap_or(1);
                serde_json::Value::Array(vec![serde_json::Value::Null; count])
            }
            _ => serde_json::Value::Null,
        };
        self.send_response(id_val, reply);
    }

    fn handle_incoming(&mut self, mut val: serde_json::Value) -> Option<bool> {
        let has_id = val.get("id").is_some() && !val.get("id").unwrap().is_null();
        let method = val
            .get("method")
            .and_then(|m| m.as_str())
            .map(str::to_owned);

        match (has_id, method) {
            // Response to client request
            (true, None) => {
                let id = val.get("id").and_then(|v| v.as_u64())?;
                let kind = self.pending_requests.remove(&id)?;

                if let Some(err_val) = val.get("error").filter(|v| !v.is_null()) {
                    let msg = err_val
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("LSP JSON-RPC error")
                        .to_string();
                    match kind {
                        PendingRequestKind::Initialize => {
                            self.set_state(ClientState::Error);
                            self.emit(LspEvent::Error { message: msg });
                        }
                        PendingRequestKind::Definition => {
                            self.emit(LspEvent::DefinitionResult {
                                request_id: id,
                                target: None,
                            });
                        }
                        PendingRequestKind::References => {
                            self.emit(LspEvent::ReferencesResult {
                                request_id: id,
                                targets: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::Implementation => {
                            self.emit(LspEvent::ImplementationResult {
                                request_id: id,
                                targets: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::TypeDefinition => {
                            self.emit(LspEvent::TypeDefinitionResult {
                                request_id: id,
                                targets: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::WorkspaceSymbols => {
                            self.emit(LspEvent::WorkspaceSymbolsResult {
                                request_id: id,
                                symbols: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::SignatureHelp => {
                            self.emit(LspEvent::SignatureHelpResult {
                                request_id: id,
                                info: None,
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::InlayHints => {
                            let path = self.pending_paths.remove(&id).unwrap_or_default();
                            self.emit(LspEvent::InlayHintsResult {
                                request_id: id,
                                path,
                                hints: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::DocumentHighlight => {
                            let path = self.pending_paths.remove(&id).unwrap_or_default();
                            self.emit(LspEvent::DocumentHighlightResult {
                                request_id: id,
                                path,
                                highlights: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::SemanticTokensFull => {
                            let path = self.pending_paths.remove(&id).unwrap_or_default();
                            self.emit(LspEvent::SemanticTokensResult {
                                request_id: id,
                                path,
                                data: Vec::new(),
                                result_id: None,
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::CallHierarchyPrepare
                        | PendingRequestKind::CallHierarchyIncoming
                        | PendingRequestKind::CallHierarchyOutgoing => {
                            self.emit(LspEvent::CallHierarchyResult {
                                request_id: id,
                                items: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::TypeHierarchyPrepare
                        | PendingRequestKind::TypeHierarchySupertypes
                        | PendingRequestKind::TypeHierarchySubtypes => {
                            self.emit(LspEvent::TypeHierarchyResult {
                                request_id: id,
                                items: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::Completion => {
                            self.emit(LspEvent::CompletionResult {
                                request_id: id,
                                items: Vec::new(),
                                is_incomplete: false,
                            });
                        }
                        PendingRequestKind::Hover => {
                            self.emit(LspEvent::HoverResult {
                                request_id: id,
                                info: None,
                            });
                        }
                        PendingRequestKind::PrepareRename => {
                            self.emit(LspEvent::PrepareRenameResult {
                                request_id: id,
                                range: None,
                                placeholder: None,
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::Rename => {
                            self.emit(LspEvent::RenameResult {
                                request_id: id,
                                edits_by_path: Vec::new(),
                                unsupported_ops: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::DocumentSymbols => {
                            self.emit(LspEvent::DocumentSymbolsResult {
                                request_id: id,
                                symbols: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::CodeActions => {
                            self.emit(LspEvent::CodeActionsResult {
                                request_id: id,
                                actions: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::CodeActionResolve => {
                            self.emit(LspEvent::CodeActionResolved {
                                request_id: id,
                                action: None,
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::ExecuteCommand => {
                            self.emit(LspEvent::ExecuteCommandResult {
                                request_id: id,
                                ok: false,
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::Formatting | PendingRequestKind::RangeFormatting => {
                            self.pending_formatting.remove(&id);
                            self.pending_paths.remove(&id);
                            self.emit(LspEvent::FormatResult {
                                request_id: id,
                                edits: Vec::new(),
                                timed_out: false,
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::OrganizeImports => {
                            self.pending_paths.remove(&id);
                            self.emit(LspEvent::OrganizeImportsResult {
                                request_id: id,
                                edits: Vec::new(),
                                error: Some(msg),
                            });
                        }
                        PendingRequestKind::OrganizeImportsResolve => {
                            if let Some((orig_id, _)) = self.pending_organize_resolve.remove(&id) {
                                self.emit(LspEvent::OrganizeImportsResult {
                                    request_id: orig_id,
                                    edits: Vec::new(),
                                    error: Some(msg),
                                });
                            }
                        }
                        PendingRequestKind::OrganizeImportsExecuteCommand => {
                            if let Some((orig_id, _)) = self.pending_organize_execute.remove(&id) {
                                self.emit(LspEvent::OrganizeImportsResult {
                                    request_id: orig_id,
                                    edits: Vec::new(),
                                    error: Some(msg),
                                });
                            }
                        }
                        PendingRequestKind::Shutdown => {
                            return Some(true);
                        }
                    }
                    return None;
                }

                let result = val
                    .as_object_mut()
                    .and_then(|map| map.remove("result"))
                    .unwrap_or(serde_json::Value::Null);
                match kind {
                    PendingRequestKind::Initialize => {
                        let type_hierarchy_cap = result
                            .get("capabilities")
                            .and_then(|c| c.get("typeHierarchyProvider"))
                            .is_some_and(|v| {
                                !matches!(
                                    v,
                                    serde_json::Value::Null | serde_json::Value::Bool(false)
                                )
                            });
                        match serde_json::from_value::<lsp_types::InitializeResult>(result) {
                            Ok(init_res) => {
                                let encoding = PositionEncoding::from_lsp_kind(
                                    init_res.capabilities.position_encoding.as_ref(),
                                );
                                self.encoding = encoding;
                                self.encoding_code
                                    .store(encoding_to_u8(encoding), Ordering::Release);
                                self.type_hierarchy_supported
                                    .store(type_hierarchy_cap, Ordering::Release);
                                if let Some(legend) =
                                    extract_semantic_tokens_legend(&init_res.capabilities)
                                {
                                    let _ = self.semantic_tokens_legend.set(legend);
                                }
                                let _ = self.server_caps.set(init_res.capabilities);
                                self.send_notification(
                                    "initialized",
                                    lsp_types::InitializedParams {},
                                );
                                self.initialized = true;
                                self.set_state(ClientState::Ready);
                                self.emit(LspEvent::Initialized {
                                    position_encoding: encoding,
                                });
                                let deferred = std::mem::take(&mut self.deferred_cmds);
                                for cmd in deferred {
                                    self.handle_doc_command(cmd);
                                }
                            }
                            Err(err) => {
                                self.set_state(ClientState::Error);
                                self.emit(LspEvent::Error {
                                    message: format!("failed to parse InitializeResult: {err}"),
                                });
                            }
                        }
                    }
                    PendingRequestKind::Definition => {
                        let parsed = if result.is_null() {
                            None
                        } else {
                            serde_json::from_value::<Option<lsp_types::GotoDefinitionResponse>>(
                                result,
                            )
                            .ok()
                            .flatten()
                        };
                        let target = parse_goto_definition_response(parsed).map(|t| {
                            let norm = normalize_path(&t.path);
                            let cached_text = self.docs.get(&norm).map(|d| d.text.as_str());
                            let mut converted = protocol::convert_location_target_col(
                                t,
                                cached_text,
                                self.encoding,
                            );
                            converted.path = norm;
                            converted
                        });
                        self.emit(LspEvent::DefinitionResult {
                            request_id: id,
                            target,
                        });
                    }
                    PendingRequestKind::References
                    | PendingRequestKind::Implementation
                    | PendingRequestKind::TypeDefinition => {
                        match crate::features::parse_locations_value(result) {
                            Ok(raw_targets) => {
                                let targets: Vec<LocationTarget> = raw_targets
                                    .into_iter()
                                    .map(|t| {
                                        let norm = normalize_path(&t.path);
                                        let cached_text =
                                            self.docs.get(&norm).map(|d| d.text.as_str());
                                        let mut converted = protocol::convert_location_target_col(
                                            t,
                                            cached_text,
                                            self.encoding,
                                        );
                                        converted.path = norm;
                                        converted
                                    })
                                    .collect();
                                match kind {
                                    PendingRequestKind::References => {
                                        self.emit(LspEvent::ReferencesResult {
                                            request_id: id,
                                            targets,
                                            error: None,
                                        })
                                    }
                                    PendingRequestKind::Implementation => {
                                        self.emit(LspEvent::ImplementationResult {
                                            request_id: id,
                                            targets,
                                            error: None,
                                        })
                                    }
                                    _ => self.emit(LspEvent::TypeDefinitionResult {
                                        request_id: id,
                                        targets,
                                        error: None,
                                    }),
                                }
                            }
                            Err(err) => match kind {
                                PendingRequestKind::References => {
                                    self.emit(LspEvent::ReferencesResult {
                                        request_id: id,
                                        targets: Vec::new(),
                                        error: Some(err),
                                    })
                                }
                                PendingRequestKind::Implementation => {
                                    self.emit(LspEvent::ImplementationResult {
                                        request_id: id,
                                        targets: Vec::new(),
                                        error: Some(err),
                                    })
                                }
                                _ => self.emit(LspEvent::TypeDefinitionResult {
                                    request_id: id,
                                    targets: Vec::new(),
                                    error: Some(err),
                                }),
                            },
                        }
                    }
                    PendingRequestKind::WorkspaceSymbols => {
                        match crate::features::parse_workspace_symbols_response_value(result) {
                            Ok(mut symbols) => {
                                for sym in &mut symbols {
                                    let norm = normalize_path(&sym.target.path);
                                    let cached_text = self.docs.get(&norm).map(|d| d.text.as_str());
                                    let mut converted = protocol::convert_location_target_col(
                                        sym.target.clone(),
                                        cached_text,
                                        self.encoding,
                                    );
                                    converted.path = norm;
                                    sym.target = converted;
                                }
                                self.emit(LspEvent::WorkspaceSymbolsResult {
                                    request_id: id,
                                    symbols,
                                    error: None,
                                });
                            }
                            Err(err) => self.emit(LspEvent::WorkspaceSymbolsResult {
                                request_id: id,
                                symbols: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::SignatureHelp => {
                        match crate::features::parse_signature_help_response_value(result) {
                            Ok(info) => self.emit(LspEvent::SignatureHelpResult {
                                request_id: id,
                                info,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::SignatureHelpResult {
                                request_id: id,
                                info: None,
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::InlayHints => {
                        let path = self.pending_paths.remove(&id).unwrap_or_default();
                        let cached_text = self.docs.get(&path).map(|d| d.text.as_str());
                        match crate::features::parse_inlay_hints_response_value(
                            result,
                            cached_text,
                            self.encoding,
                        ) {
                            Ok(hints) => self.emit(LspEvent::InlayHintsResult {
                                request_id: id,
                                path,
                                hints,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::InlayHintsResult {
                                request_id: id,
                                path,
                                hints: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::DocumentHighlight => {
                        let path = self.pending_paths.remove(&id).unwrap_or_default();
                        let cached_text = self.docs.get(&path).map(|d| d.text.as_str());
                        match crate::features::parse_document_highlights_response_value(
                            result,
                            cached_text,
                            self.encoding,
                        ) {
                            Ok(highlights) => self.emit(LspEvent::DocumentHighlightResult {
                                request_id: id,
                                path,
                                highlights,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::DocumentHighlightResult {
                                request_id: id,
                                path,
                                highlights: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::SemanticTokensFull => {
                        let path = self.pending_paths.remove(&id).unwrap_or_default();
                        match crate::features::parse_semantic_tokens_response_value(result) {
                            Ok((data, result_id)) => self.emit(LspEvent::SemanticTokensResult {
                                request_id: id,
                                path,
                                data,
                                result_id,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::SemanticTokensResult {
                                request_id: id,
                                path,
                                data: Vec::new(),
                                result_id: None,
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::CallHierarchyPrepare
                    | PendingRequestKind::CallHierarchyIncoming
                    | PendingRequestKind::CallHierarchyOutgoing => {
                        let docs = &self.docs;
                        let lookup = |p: &Path| docs.get(p).map(|d| d.text.as_str());
                        let res = match kind {
                            PendingRequestKind::CallHierarchyPrepare => {
                                crate::features::parse_call_hierarchy_prepare_borrowed(
                                    result,
                                    self.encoding,
                                    lookup,
                                )
                            }
                            PendingRequestKind::CallHierarchyIncoming => {
                                crate::features::parse_call_hierarchy_incoming_borrowed(
                                    result,
                                    self.encoding,
                                    lookup,
                                )
                            }
                            _ => crate::features::parse_call_hierarchy_outgoing_borrowed(
                                result,
                                self.encoding,
                                lookup,
                            ),
                        };
                        match res {
                            Ok(pairs) => {
                                let mut items = Vec::with_capacity(pairs.len());
                                for (info, raw) in pairs {
                                    self.call_hierarchy_cache.insert(
                                        (
                                            info.target.path.clone(),
                                            info.selection_line,
                                            info.selection_col_utf16,
                                        ),
                                        raw,
                                    );
                                    items.push(info);
                                }
                                self.emit(LspEvent::CallHierarchyResult {
                                    request_id: id,
                                    items,
                                    error: None,
                                });
                            }
                            Err(err) => self.emit(LspEvent::CallHierarchyResult {
                                request_id: id,
                                items: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::TypeHierarchyPrepare
                    | PendingRequestKind::TypeHierarchySupertypes
                    | PendingRequestKind::TypeHierarchySubtypes => {
                        let docs = &self.docs;
                        let lookup = |p: &Path| docs.get(p).map(|d| d.text.as_str());
                        match crate::features::parse_type_hierarchy_items_borrowed(
                            result,
                            self.encoding,
                            lookup,
                        ) {
                            Ok(pairs) => {
                                let mut items = Vec::with_capacity(pairs.len());
                                for (info, raw) in pairs {
                                    self.type_hierarchy_cache.insert(
                                        (
                                            info.target.path.clone(),
                                            info.selection_line,
                                            info.selection_col_utf16,
                                        ),
                                        raw,
                                    );
                                    items.push(info);
                                }
                                self.emit(LspEvent::TypeHierarchyResult {
                                    request_id: id,
                                    items,
                                    error: None,
                                });
                            }
                            Err(err) => self.emit(LspEvent::TypeHierarchyResult {
                                request_id: id,
                                items: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::Completion => {
                        let parsed = crate::features::parse_completion_response_value(
                            result,
                            self.max_completion_items,
                        );
                        let (items, is_incomplete) = match parsed {
                            Some(p) => (p.items, p.is_incomplete),
                            None => (Vec::new(), false),
                        };
                        self.emit(LspEvent::CompletionResult {
                            request_id: id,
                            items,
                            is_incomplete,
                        });
                    }
                    PendingRequestKind::Hover => {
                        let info = crate::features::parse_hover_response_value(result);
                        self.emit(LspEvent::HoverResult {
                            request_id: id,
                            info,
                        });
                    }
                    PendingRequestKind::PrepareRename => {
                        match crate::features::parse_prepare_rename_response_value(result) {
                            Ok(Some(info)) => self.emit(LspEvent::PrepareRenameResult {
                                request_id: id,
                                range: info.range,
                                placeholder: info.placeholder,
                                error: None,
                            }),
                            Ok(None) => self.emit(LspEvent::PrepareRenameResult {
                                request_id: id,
                                range: None,
                                placeholder: None,
                                error: Some("rename not available at position".to_string()),
                            }),
                            Err(err) => self.emit(LspEvent::PrepareRenameResult {
                                request_id: id,
                                range: None,
                                placeholder: None,
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::Rename => {
                        match crate::features::parse_workspace_edit_value(result) {
                            Ok(parsed) => self.emit(LspEvent::RenameResult {
                                request_id: id,
                                edits_by_path: parsed.edits_by_path,
                                unsupported_ops: parsed.unsupported_ops,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::RenameResult {
                                request_id: id,
                                edits_by_path: Vec::new(),
                                unsupported_ops: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::DocumentSymbols => {
                        match crate::features::parse_document_symbols_response_value(result) {
                            Ok(symbols) => self.emit(LspEvent::DocumentSymbolsResult {
                                request_id: id,
                                symbols,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::DocumentSymbolsResult {
                                request_id: id,
                                symbols: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::CodeActions => {
                        match crate::features::parse_code_actions_response_value(result) {
                            Ok(actions) => self.emit(LspEvent::CodeActionsResult {
                                request_id: id,
                                actions,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::CodeActionsResult {
                                request_id: id,
                                actions: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::CodeActionResolve => {
                        match crate::features::parse_code_action_item_value(result) {
                            Ok(action) => self.emit(LspEvent::CodeActionResolved {
                                request_id: id,
                                action,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::CodeActionResolved {
                                request_id: id,
                                action: None,
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::ExecuteCommand => {
                        self.emit(LspEvent::ExecuteCommandResult {
                            request_id: id,
                            ok: true,
                            error: None,
                        });
                    }
                    PendingRequestKind::Formatting | PendingRequestKind::RangeFormatting => {
                        self.pending_formatting.remove(&id);
                        let path = self.pending_paths.remove(&id);
                        let cached_text = path
                            .as_ref()
                            .and_then(|p| self.docs.get(p))
                            .map(|d| d.text.as_str());
                        match crate::features::parse_formatting_response_value_with_encoding(
                            result,
                            cached_text,
                            self.encoding,
                        ) {
                            Ok(edits) => self.emit(LspEvent::FormatResult {
                                request_id: id,
                                edits,
                                timed_out: false,
                                error: None,
                            }),
                            Err(err) => self.emit(LspEvent::FormatResult {
                                request_id: id,
                                edits: Vec::new(),
                                timed_out: false,
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::OrganizeImports => {
                        let path = self.pending_paths.remove(&id).unwrap_or_default();
                        let cached_text = self.docs.get(&path).map(|d| d.text.as_str());
                        match crate::features::parse_organize_imports_response_value(
                            result,
                            &path,
                            cached_text,
                            self.encoding,
                        ) {
                            Ok(parsed) => {
                                if !parsed.edits.is_empty() {
                                    if let Some(cmd) = parsed.command {
                                        let exec_id =
                                            self.next_req_id.fetch_add(1, Ordering::Relaxed);
                                        let params = lsp_types::ExecuteCommandParams {
                                            command: cmd.command,
                                            arguments: cmd.arguments.unwrap_or_default(),
                                            work_done_progress_params: Default::default(),
                                        };
                                        self.send_request(
                                            exec_id,
                                            "workspace/executeCommand",
                                            params,
                                            PendingRequestKind::ExecuteCommand,
                                        );
                                    }
                                    self.emit(LspEvent::OrganizeImportsResult {
                                        request_id: id,
                                        edits: parsed.edits,
                                        error: None,
                                    });
                                } else if let Some(raw_resolve) = parsed.resolve_raw {
                                    let resolve_id =
                                        self.next_req_id.fetch_add(1, Ordering::Relaxed);
                                    self.pending_organize_resolve.insert(resolve_id, (id, path));
                                    self.send_request(
                                        resolve_id,
                                        "codeAction/resolve",
                                        raw_resolve,
                                        PendingRequestKind::OrganizeImportsResolve,
                                    );
                                    if !self.pending_requests.contains_key(&resolve_id) {
                                        self.pending_organize_resolve.remove(&resolve_id);
                                        self.emit(LspEvent::OrganizeImportsResult {
                                            request_id: id,
                                            edits: Vec::new(),
                                            error: Some(
                                                "failed to send codeAction/resolve".to_string(),
                                            ),
                                        });
                                    }
                                } else if let Some(cmd) = parsed.command {
                                    let exec_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
                                    let params = lsp_types::ExecuteCommandParams {
                                        command: cmd.command,
                                        arguments: cmd.arguments.unwrap_or_default(),
                                        work_done_progress_params: Default::default(),
                                    };
                                    self.pending_organize_execute.insert(exec_id, (id, path));
                                    self.send_request(
                                        exec_id,
                                        "workspace/executeCommand",
                                        params,
                                        PendingRequestKind::OrganizeImportsExecuteCommand,
                                    );
                                    if !self.pending_requests.contains_key(&exec_id) {
                                        self.pending_organize_execute.remove(&exec_id);
                                        self.emit(LspEvent::OrganizeImportsResult {
                                            request_id: id,
                                            edits: Vec::new(),
                                            error: Some(
                                                "failed to send workspace/executeCommand"
                                                    .to_string(),
                                            ),
                                        });
                                    }
                                } else {
                                    self.emit(LspEvent::OrganizeImportsResult {
                                        request_id: id,
                                        edits: Vec::new(),
                                        error: None,
                                    });
                                }
                            }
                            Err(err) => self.emit(LspEvent::OrganizeImportsResult {
                                request_id: id,
                                edits: Vec::new(),
                                error: Some(err),
                            }),
                        }
                    }
                    PendingRequestKind::OrganizeImportsResolve => {
                        if let Some((orig_id, path)) = self.pending_organize_resolve.remove(&id) {
                            let cached_text = self.docs.get(&path).map(|d| d.text.as_str());
                            let wrapped = serde_json::Value::Array(vec![result]);
                            match crate::features::parse_organize_imports_response_value(
                                wrapped,
                                &path,
                                cached_text,
                                self.encoding,
                            ) {
                                Ok(parsed) => {
                                    if !parsed.edits.is_empty() {
                                        if let Some(cmd) = parsed.command {
                                            let exec_id =
                                                self.next_req_id.fetch_add(1, Ordering::Relaxed);
                                            let params = lsp_types::ExecuteCommandParams {
                                                command: cmd.command,
                                                arguments: cmd.arguments.unwrap_or_default(),
                                                work_done_progress_params: Default::default(),
                                            };
                                            self.send_request(
                                                exec_id,
                                                "workspace/executeCommand",
                                                params,
                                                PendingRequestKind::ExecuteCommand,
                                            );
                                        }
                                        self.emit(LspEvent::OrganizeImportsResult {
                                            request_id: orig_id,
                                            edits: parsed.edits,
                                            error: None,
                                        });
                                    } else if let Some(cmd) = parsed.command {
                                        let exec_id =
                                            self.next_req_id.fetch_add(1, Ordering::Relaxed);
                                        let params = lsp_types::ExecuteCommandParams {
                                            command: cmd.command,
                                            arguments: cmd.arguments.unwrap_or_default(),
                                            work_done_progress_params: Default::default(),
                                        };
                                        self.pending_organize_execute
                                            .insert(exec_id, (orig_id, path));
                                        self.send_request(
                                            exec_id,
                                            "workspace/executeCommand",
                                            params,
                                            PendingRequestKind::OrganizeImportsExecuteCommand,
                                        );
                                        if !self.pending_requests.contains_key(&exec_id) {
                                            self.pending_organize_execute.remove(&exec_id);
                                            self.emit(LspEvent::OrganizeImportsResult {
                                                request_id: orig_id,
                                                edits: Vec::new(),
                                                error: Some(
                                                    "failed to send workspace/executeCommand"
                                                        .to_string(),
                                                ),
                                            });
                                        }
                                    } else {
                                        self.emit(LspEvent::OrganizeImportsResult {
                                            request_id: orig_id,
                                            edits: Vec::new(),
                                            error: None,
                                        });
                                    }
                                }
                                Err(err) => self.emit(LspEvent::OrganizeImportsResult {
                                    request_id: orig_id,
                                    edits: Vec::new(),
                                    error: Some(err),
                                }),
                            }
                        }
                    }
                    PendingRequestKind::OrganizeImportsExecuteCommand => {
                        if let Some((orig_id, path)) = self.pending_organize_execute.remove(&id) {
                            let cached_text = self.docs.get(&path).map(|d| d.text.as_str());
                            let edits = crate::features::extract_organize_edits_from_command_result(
                                &result,
                                &path,
                                cached_text,
                                self.encoding,
                            );
                            self.emit(LspEvent::OrganizeImportsResult {
                                request_id: orig_id,
                                edits,
                                error: None,
                            });
                        }
                    }
                    PendingRequestKind::Shutdown => {
                        return Some(true);
                    }
                }
            }
            // Server-to-client request
            (true, Some(method_name)) => {
                self.handle_server_request(&val, &method_name);
            }
            // Notification from server
            (false, Some(method_name)) => {
                if method_name == "textDocument/publishDiagnostics"
                    && let Some(params_val) = val.as_object_mut().and_then(|m| m.remove("params"))
                    && let Ok(params) =
                        serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(params_val)
                    && let Some(raw_path) = uri_to_path(&params.uri)
                {
                    let norm = normalize_path(&raw_path);
                    let cached_text = self.docs.get(&norm).map(|d| d.text.as_str());
                    if let Some((_, diagnostics)) =
                        parse_publish_diagnostics_with_text(&params, cached_text, self.encoding)
                    {
                        self.emit(LspEvent::Diagnostics {
                            path: norm,
                            diagnostics,
                        });
                    }
                }
            }
            (false, None) => {}
        }
        None
    }

    fn perform_shutdown(&mut self, cmd_rx: &mpsc::Receiver<CoordMsg>, ack: mpsc::Sender<()>) {
        // Discard all pending debounced didChange entries and in-flight non-shutdown requests.
        self.pending_changes.clear();
        self.deferred_cmds.clear();
        self.pending_requests.clear();
        self.pending_paths.clear();
        self.pending_organize_resolve.clear();
        self.pending_organize_execute.clear();
        self.call_hierarchy_cache.clear();
        self.type_hierarchy_cache.clear();

        let shutdown_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        self.send_request(
            shutdown_id,
            "shutdown",
            serde_json::Value::Null,
            PendingRequestKind::Shutdown,
        );

        let deadline = Instant::now() + SHUTDOWN_RESPONSE_TIMEOUT;
        let mut clean_ack = false;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match cmd_rx.recv_timeout(remaining) {
                Ok(CoordMsg::Incoming(val)) => {
                    let has_id = val.get("id").is_some_and(|v| !v.is_null());
                    let method = val.get("method").and_then(|m| m.as_str());
                    match (has_id, method) {
                        // Only match the shutdown response; ignore late initialize/definition responses.
                        (true, None) => {
                            if val.get("id").and_then(|v| v.as_u64()) == Some(shutdown_id) {
                                self.pending_requests.remove(&shutdown_id);
                                clean_ack = true;
                                break;
                            }
                        }
                        // Unblock server-to-client requests so the server can finish shutting down.
                        (true, Some(method_name)) => {
                            self.handle_server_request(&val, method_name);
                        }
                        // Ignore notifications (e.g., publishDiagnostics) during shutdown.
                        _ => {}
                    }
                }
                Ok(CoordMsg::ReaderClosed(_)) => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }

        self.send_notification("exit", serde_json::Value::Null);
        // Drop writer (closing stdin pipe).
        self.writer = None;
        self.set_state(ClientState::Disconnected);
        self.emit(LspEvent::Exited { clean: clean_ack });
        let _ = ack.send(());
    }
}

#[allow(clippy::too_many_arguments)]
fn run_coordinator<W: Write, F: FnMut(LspEvent)>(
    workspace_uri: lsp_types::Uri,
    workspace_name: String,
    writer: W,
    cmd_rx: mpsc::Receiver<CoordMsg>,
    state_code: Arc<AtomicU8>,
    encoding_code: Arc<AtomicU8>,
    server_caps: Arc<OnceLock<lsp_types::ServerCapabilities>>,
    type_hierarchy_supported: Arc<AtomicBool>,
    semantic_tokens_legend: Arc<OnceLock<lumen_core::SemanticTokenLegend>>,
    next_req_id: Arc<AtomicU64>,
    max_completion_items: usize,
    initialization_options: Option<serde_json::Value>,
    on_event: F,
) {
    let mut ctx = CoordContext {
        writer: Some(writer),
        docs: HashMap::new(),
        pending_changes: HashMap::new(),
        pending_requests: HashMap::new(),
        pending_formatting: HashMap::new(),
        pending_paths: HashMap::new(),
        pending_organize_resolve: HashMap::new(),
        pending_organize_execute: HashMap::new(),
        call_hierarchy_cache: BoundedHierarchyCache::new(HIERARCHY_CACHE_MAX_ENTRIES),
        type_hierarchy_cache: BoundedHierarchyCache::new(HIERARCHY_CACHE_MAX_ENTRIES),
        deferred_cmds: Vec::new(),
        state_code,
        encoding_code,
        server_caps,
        type_hierarchy_supported,
        semantic_tokens_legend,
        next_req_id,
        max_completion_items,
        on_event,
        initialized: false,
        encoding: PositionEncoding::Utf16,
    };

    #[allow(deprecated)]
    let init_params = lsp_types::InitializeParams {
        process_id: Some(std::process::id()),
        root_uri: Some(workspace_uri.clone()),
        workspace_folders: Some(vec![lsp_types::WorkspaceFolder {
            uri: workspace_uri,
            name: workspace_name,
        }]),
        capabilities: lsp_types::ClientCapabilities {
            general: Some(lsp_types::GeneralClientCapabilities {
                position_encodings: Some(vec![
                    lsp_types::PositionEncodingKind::UTF32,
                    lsp_types::PositionEncodingKind::UTF8,
                    lsp_types::PositionEncodingKind::UTF16,
                ]),
                ..Default::default()
            }),
            workspace: Some(lsp_types::WorkspaceClientCapabilities {
                symbol: Some(lsp_types::WorkspaceSymbolClientCapabilities {
                    dynamic_registration: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            text_document: Some(lsp_types::TextDocumentClientCapabilities {
                synchronization: Some(lsp_types::TextDocumentSyncClientCapabilities {
                    did_save: Some(true),
                    ..Default::default()
                }),
                publish_diagnostics: Some(lsp_types::PublishDiagnosticsClientCapabilities {
                    ..Default::default()
                }),
                definition: Some(lsp_types::GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                references: Some(lsp_types::ReferenceClientCapabilities {
                    dynamic_registration: Some(false),
                }),
                implementation: Some(lsp_types::GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                type_definition: Some(lsp_types::GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                signature_help: Some(lsp_types::SignatureHelpClientCapabilities {
                    dynamic_registration: Some(false),
                    signature_information: Some(lsp_types::SignatureInformationSettings {
                        documentation_format: Some(vec![
                            lsp_types::MarkupKind::Markdown,
                            lsp_types::MarkupKind::PlainText,
                        ]),
                        parameter_information: Some(lsp_types::ParameterInformationSettings {
                            label_offset_support: Some(true),
                        }),
                        active_parameter_support: Some(true),
                    }),
                    context_support: Some(true),
                }),
                inlay_hint: Some(lsp_types::InlayHintClientCapabilities {
                    dynamic_registration: Some(false),
                    resolve_support: None,
                }),
                document_highlight: Some(lsp_types::DocumentHighlightClientCapabilities {
                    dynamic_registration: Some(false),
                }),
                semantic_tokens: Some(lsp_types::SemanticTokensClientCapabilities {
                    dynamic_registration: Some(false),
                    requests: lsp_types::SemanticTokensClientCapabilitiesRequests {
                        range: Some(false),
                        full: Some(lsp_types::SemanticTokensFullOptions::Bool(true)),
                    },
                    token_types: vec![
                        lsp_types::SemanticTokenType::NAMESPACE,
                        lsp_types::SemanticTokenType::TYPE,
                        lsp_types::SemanticTokenType::CLASS,
                        lsp_types::SemanticTokenType::ENUM,
                        lsp_types::SemanticTokenType::INTERFACE,
                        lsp_types::SemanticTokenType::STRUCT,
                        lsp_types::SemanticTokenType::TYPE_PARAMETER,
                        lsp_types::SemanticTokenType::PARAMETER,
                        lsp_types::SemanticTokenType::VARIABLE,
                        lsp_types::SemanticTokenType::PROPERTY,
                        lsp_types::SemanticTokenType::ENUM_MEMBER,
                        lsp_types::SemanticTokenType::EVENT,
                        lsp_types::SemanticTokenType::FUNCTION,
                        lsp_types::SemanticTokenType::METHOD,
                        lsp_types::SemanticTokenType::MACRO,
                        lsp_types::SemanticTokenType::KEYWORD,
                        lsp_types::SemanticTokenType::MODIFIER,
                        lsp_types::SemanticTokenType::COMMENT,
                        lsp_types::SemanticTokenType::STRING,
                        lsp_types::SemanticTokenType::NUMBER,
                        lsp_types::SemanticTokenType::REGEXP,
                        lsp_types::SemanticTokenType::OPERATOR,
                        lsp_types::SemanticTokenType::DECORATOR,
                    ],
                    token_modifiers: vec![
                        lsp_types::SemanticTokenModifier::DECLARATION,
                        lsp_types::SemanticTokenModifier::DEFINITION,
                        lsp_types::SemanticTokenModifier::READONLY,
                        lsp_types::SemanticTokenModifier::STATIC,
                        lsp_types::SemanticTokenModifier::DEPRECATED,
                        lsp_types::SemanticTokenModifier::ABSTRACT,
                        lsp_types::SemanticTokenModifier::ASYNC,
                        lsp_types::SemanticTokenModifier::MODIFICATION,
                        lsp_types::SemanticTokenModifier::DOCUMENTATION,
                        lsp_types::SemanticTokenModifier::DEFAULT_LIBRARY,
                    ],
                    formats: vec![lsp_types::TokenFormat::RELATIVE],
                    overlapping_token_support: Some(false),
                    multiline_token_support: Some(false),
                    server_cancel_support: Some(false),
                    augments_syntax_tokens: Some(true),
                }),
                call_hierarchy: Some(lsp_types::CallHierarchyClientCapabilities {
                    dynamic_registration: Some(false),
                }),
                type_hierarchy: Some(lsp_types::TypeHierarchyClientCapabilities {
                    dynamic_registration: Some(false),
                }),
                folding_range: Some(lsp_types::FoldingRangeClientCapabilities {
                    dynamic_registration: Some(false),
                    line_folding_only: Some(true),
                    ..Default::default()
                }),
                range_formatting: Some(lsp_types::DocumentRangeFormattingClientCapabilities {
                    dynamic_registration: Some(false),
                }),
                code_action: Some(lsp_types::CodeActionClientCapabilities {
                    dynamic_registration: Some(false),
                    code_action_literal_support: Some(lsp_types::CodeActionLiteralSupport {
                        code_action_kind: lsp_types::CodeActionKindLiteralSupport {
                            value_set: vec![
                                "quickfix".to_string(),
                                "refactor".to_string(),
                                "refactor.extract".to_string(),
                                "refactor.inline".to_string(),
                                "refactor.rewrite".to_string(),
                                "source".to_string(),
                                "source.organizeImports".to_string(),
                                "source.fixAll".to_string(),
                            ],
                        },
                    }),
                    is_preferred_support: Some(true),
                    disabled_support: Some(true),
                    data_support: Some(true),
                    resolve_support: Some(lsp_types::CodeActionCapabilityResolveSupport {
                        properties: vec!["edit".to_string()],
                    }),
                    honors_change_annotations: Some(false),
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        initialization_options,
        ..Default::default()
    };

    ctx.send_request(1, "initialize", init_params, PendingRequestKind::Initialize);

    loop {
        ctx.flush_expired_formatting(Instant::now());
        let next_changes = ctx.pending_changes.values().copied().min();
        let next_format = ctx.pending_formatting.values().copied().min();
        let next_deadline = match (next_changes, next_format) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let msg = match next_deadline {
            None => match cmd_rx.recv() {
                Ok(m) => m,
                Err(_) => break,
            },
            Some(deadline) => {
                let now = Instant::now();
                if deadline <= now {
                    ctx.flush_expired_changes(now);
                    ctx.flush_expired_formatting(now);
                    continue;
                }
                match cmd_rx.recv_timeout(deadline - now) {
                    Ok(m) => m,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let now = Instant::now();
                        ctx.flush_expired_changes(now);
                        ctx.flush_expired_formatting(now);
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        };

        match msg {
            CoordMsg::Shutdown { ack } => {
                ctx.perform_shutdown(&cmd_rx, ack);
                break;
            }
            CoordMsg::Incoming(val) => {
                ctx.handle_incoming(val);
            }
            CoordMsg::ReaderClosed(err_msg) => {
                ctx.pending_changes.clear();
                ctx.writer = None;
                let current_state = ClientState::from_u8(ctx.state_code.load(Ordering::Acquire));
                if let Some(err) = err_msg {
                    ctx.set_state(ClientState::Error);
                    ctx.emit(LspEvent::Error { message: err });
                } else if current_state != ClientState::Error {
                    ctx.set_state(ClientState::Disconnected);
                }
                ctx.emit(LspEvent::Exited { clean: false });
                break;
            }
            doc_cmd => {
                if ctx.initialized {
                    ctx.handle_doc_command(doc_cmd);
                } else {
                    ctx.deferred_cmds.push(doc_cmd);
                }
            }
        }
    }
}

fn infer_language_id(path: &Path) -> &'static str {
    manager::language_id_for_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recv_until<T>(
        rx: &mpsc::Receiver<LspEvent>,
        mut pred: impl FnMut(&LspEvent) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for LspEvent");
            if let Ok(ev) = rx.recv_timeout(remaining)
                && let Some(v) = pred(&ev)
            {
                return v;
            }
        }
    }

    #[test]
    fn default_client_is_disconnected_and_zero_threads() {
        let client = LspClient::new();
        assert_eq!(client.state(), ClientState::Disconnected);
        assert_eq!(client.position_encoding(), PositionEncoding::Utf16);
        assert!(client.server_capabilities().is_none());
        assert_eq!(
            LspServerConfig::rust_analyzer(),
            LspServerConfig {
                program: "rust-analyzer".to_string(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn start_with_io_handles_initialize_error_and_ready_definition_error() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();

        let (ev_tx, ev_rx) = mpsc::channel();
        let mut client = LspClient::new();
        let workspace = std::env::temp_dir();

        let server_thread = thread::spawn(move || {
            // Read initialize
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            assert_eq!(init_val["method"], "initialize");
            let init_id = init_val["id"].as_u64().unwrap();

            // Send error response for initialize
            let err_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_id,
                "error": { "code": -32600, "message": "init failed" }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&err_resp).unwrap())
                .unwrap();
        });

        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();

        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            ev,
            LspEvent::Error {
                message: "init failed".to_string()
            }
        );
        assert_eq!(client.state(), ClientState::Error);
        client.shutdown();
        server_thread.join().unwrap();
    }

    #[test]
    fn definition_error_keeps_client_ready_and_emits_none_target() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();

        let (ev_tx, ev_rx) = mpsc::channel();
        let mut client = LspClient::new();
        let workspace = std::env::temp_dir();
        let test_file = workspace.join("lumen_lsp_unit_def_err.rs");
        std::fs::write(&test_file, "fn main() {}\n").unwrap();

        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": {
                    "capabilities": {
                        "positionEncoding": "utf-8",
                        "definitionProvider": true
                    }
                }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();

            // initialized + didOpen + definition + shutdown + exit
            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("textDocument/definition") => {
                        let err_resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "error": { "code": -32801, "message": "content modified" }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&err_resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("shutdown") => {
                        let ok_resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": null
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok_resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("exit") => break,
                    _ => {}
                }
            }
        });

        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();

        let init_ev = ev_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            init_ev,
            LspEvent::Initialized {
                position_encoding: PositionEncoding::Utf8
            }
        );
        assert_eq!(client.state(), ClientState::Ready);
        assert_eq!(client.position_encoding(), PositionEncoding::Utf8);
        assert!(client.server_capabilities().is_some());

        client.did_open(&test_file, "rust", "fn main() {}\n");
        let req_id = client.request_definition(&test_file, 0, 3).unwrap();

        let def_ev = ev_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            def_ev,
            LspEvent::DefinitionResult {
                request_id: req_id,
                target: None,
            }
        );
        assert_eq!(client.state(), ClientState::Ready);

        client.shutdown();
        assert_eq!(client.state(), ClientState::Disconnected);
        assert!(client.server_capabilities().is_none());

        server_thread.join().unwrap();
        let _ = std::fs::remove_file(&test_file);
    }

    #[test]
    fn debounce_dirty_buffer_diagnostics_server_requests_and_clean_shutdown() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();

        let (ev_tx, ev_rx) = mpsc::channel();
        let (srv_msg_tx, srv_msg_rx) = mpsc::channel::<serde_json::Value>();
        let mut client = LspClient::new();
        let workspace = std::env::temp_dir();
        let test_file = workspace.join("lumen_lsp_unit_debounce_dirty.rs");
        // Write stale disk content to verify dirty in-memory text is used for diagnostics.
        std::fs::write(&test_file, "stale\n").unwrap();
        let test_uri = path_to_uri(&test_file).unwrap();

        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": {
                    "capabilities": {
                        "positionEncoding": "utf-16",
                        "definitionProvider": true
                    }
                }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();

            // Send server-to-client requests right after initialized.
            let mut sent_srv_reqs = false;
            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                let _ = srv_msg_tx.send(val.clone());

                if val.get("method").and_then(|m| m.as_str()) == Some("initialized")
                    && !sent_srv_reqs
                {
                    sent_srv_reqs = true;
                    let cfg_req = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 900,
                        "method": "workspace/configuration",
                        "params": { "items": [{ "section": "rust-analyzer" }] }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&cfg_req).unwrap(),
                    )
                    .unwrap();

                    let reg_req = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 901,
                        "method": "client/registerCapability",
                        "params": { "registrations": [] }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&reg_req).unwrap(),
                    )
                    .unwrap();
                } else if val.get("method").and_then(|m| m.as_str())
                    == Some("textDocument/didChange")
                {
                    // Publish a diagnostic on line 0 at UTF-16 cols 2..3 (after "🦀", which is 2 UTF-16 units)
                    let diag = serde_json::json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": {
                            "uri": test_uri.as_str(),
                            "diagnostics": [{
                                "range": {
                                    "start": { "line": 0, "character": 2 },
                                    "end": { "line": 0, "character": 3 }
                                },
                                "severity": 1,
                                "message": "dirty err"
                            }]
                        }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&diag).unwrap(),
                    )
                    .unwrap();
                } else if val.get("method").and_then(|m| m.as_str()) == Some("shutdown") {
                    let ok_resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": null
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&ok_resp).unwrap(),
                    )
                    .unwrap();
                } else if val.get("method").and_then(|m| m.as_str()) == Some("exit") {
                    break;
                }
            }
        });

        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();

        assert!(matches!(
            ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LspEvent::Initialized {
                position_encoding: PositionEncoding::Utf16
            }
        ));

        client.did_open(&test_file, "rust", "initial\n");
        // Burst of rapid edits -> should coalesce into a single didChange with version 2.
        client.did_change(&test_file, "first\n");
        client.did_change(&test_file, "second\n");
        client.did_change(&test_file, "🦀x\n");

        // Wait for diagnostic emitted in response to debounced didChange.
        let diag_ev = ev_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        match diag_ev {
            LspEvent::Diagnostics { diagnostics, .. } => {
                assert_eq!(diagnostics.len(), 1);
                // Using dirty in-memory "🦀x\n" (not disk "stale\n"), UTF-16 col 2..3 maps to char col 1..2!
                assert_eq!(diagnostics[0].col_start, 1);
                assert_eq!(diagnostics[0].col_end, 2);
                assert_eq!(diagnostics[0].message, "dirty err");
            }
            other => panic!("expected Diagnostics, got {other:?}"),
        }

        // Queue another change and immediately call did_save -> flushes didChange before didSave.
        client.did_change(&test_file, "saved_text\n");
        client.did_save(&test_file, Some("saved_text\n"));

        // Queue another change and call shutdown -> must discard pending didChange without flushing!
        client.did_change(&test_file, "stale_discarded\n");
        client.shutdown();
        server_thread.join().unwrap();

        let recorded: Vec<serde_json::Value> = srv_msg_rx.try_iter().collect();
        let did_changes: Vec<&serde_json::Value> = recorded
            .iter()
            .filter(|v| v.get("method").and_then(|m| m.as_str()) == Some("textDocument/didChange"))
            .collect();
        // Exactly 2 didChanges: 1 from the debounced burst, 1 flushed by did_save; 0 from discarded shutdown edit.
        assert_eq!(did_changes.len(), 2);
        assert_eq!(
            did_changes[0]["textDocument"]["version"]
                .as_i64()
                .or_else(|| did_changes[0]["params"]["textDocument"]["version"].as_i64()),
            Some(2)
        );
        assert_eq!(
            did_changes[0]["params"]["contentChanges"][0]["text"],
            "🦀x\n"
        );
        assert_eq!(
            did_changes[1]["params"]["textDocument"]["version"].as_i64(),
            Some(3)
        );
        assert_eq!(
            did_changes[1]["params"]["contentChanges"][0]["text"],
            "saved_text\n"
        );

        // Verify server-to-client responses.
        let cfg_reply = recorded
            .iter()
            .find(|v| v.get("id").and_then(|i| i.as_i64()) == Some(900))
            .unwrap();
        assert_eq!(cfg_reply["result"], serde_json::json!([null]));
        let reg_reply = recorded
            .iter()
            .find(|v| v.get("id").and_then(|i| i.as_i64()) == Some(901))
            .unwrap();
        assert_eq!(reg_reply["result"], serde_json::Value::Null);

        let _ = std::fs::remove_file(&test_file);
    }

    #[test]
    fn shutdown_ignores_late_initialize_response() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();

        let (ev_tx, ev_rx) = mpsc::channel();
        let (srv_msg_tx, srv_msg_rx) = mpsc::channel::<serde_json::Value>();
        let (init_seen_tx, init_seen_rx) = mpsc::channel::<()>();
        let mut client = LspClient::new();
        let workspace = std::env::temp_dir();

        let server_thread = thread::spawn(move || {
            // Read initialize, signal that it arrived, but withhold response until shutdown arrives.
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            assert_eq!(init_val["method"], "initialize");
            let init_id = init_val["id"].clone();
            let _ = srv_msg_tx.send(init_val);
            let _ = init_seen_tx.send(());

            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                let _ = srv_msg_tx.send(val.clone());
                if val.get("method").and_then(|m| m.as_str()) == Some("shutdown") {
                    // Send a late initialize response BEFORE the shutdown response.
                    let late_init_resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": init_id,
                        "result": { "capabilities": {} }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&late_init_resp).unwrap(),
                    )
                    .unwrap();

                    let shutdown_resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": null
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&shutdown_resp).unwrap(),
                    )
                    .unwrap();
                } else if val.get("method").and_then(|m| m.as_str()) == Some("exit") {
                    break;
                }
            }
        });

        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();

        init_seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        client.shutdown();
        server_thread.join().unwrap();

        let methods: Vec<String> = srv_msg_rx
            .try_iter()
            .filter_map(|v| v.get("method").and_then(|m| m.as_str()).map(str::to_string))
            .collect();
        assert_eq!(methods, vec!["initialize", "shutdown", "exit"]);

        let events: Vec<LspEvent> = ev_rx.try_iter().collect();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, LspEvent::Initialized { .. })),
            "Initialized event must never fire after shutdown starts: {events:?}"
        );
        assert_eq!(events, vec![LspEvent::Exited { clean: true }]);
        assert_eq!(client.state(), ClientState::Disconnected);
    }
    #[test]
    fn completion_hover_utf16_cancel_and_trigger_chars_roundtrip() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();
        let (ev_tx, ev_rx) = mpsc::channel();
        let (seen_tx, seen_rx) = mpsc::channel::<serde_json::Value>();

        let workspace = std::env::temp_dir();
        let file = workspace.join("lumen_lsp_m10_features.rs");
        std::fs::write(&file, "// Ελληνικά 🦀\nfn main() { foo(); }\n").unwrap();

        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": {
                    "capabilities": {
                        "positionEncoding": "utf-16",
                        "completionProvider": { "triggerCharacters": [".", "->", "$"] },
                        "hoverProvider": true
                    }
                }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();

            let mut completion_count = 0usize;
            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                let _ = seen_tx.send(val.clone());
                match val["method"].as_str() {
                    Some("textDocument/completion") => {
                        completion_count += 1;
                        if completion_count == 1 {
                            assert_eq!(val["params"]["position"]["line"], 0);
                            // Greek (8 chars) + "// " + space + emoji surrogate pair
                            assert_eq!(val["params"]["position"]["character"], 14);
                            let resp = serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": val["id"],
                                "result": {
                                    "isIncomplete": true,
                                    "items": [
                                        { "label": "zeta", "sortText": "b", "kind": 3, "insertText": "zeta" },
                                        { "label": "alpha", "sortText": "a", "kind": 6, "insertText": "alpha" }
                                    ]
                                }
                            });
                            transport::write_message(
                                &mut server_write,
                                &serde_json::to_vec(&resp).unwrap(),
                            )
                            .unwrap();
                        }
                    }
                    Some("textDocument/hover") => {
                        assert_eq!(val["params"]["position"]["line"], 1);
                        assert_eq!(val["params"]["position"]["character"], 3);
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": {
                                "contents": [
                                    { "language": "rust", "value": "fn foo()" },
                                    "docs"
                                ],
                                "range": {
                                    "start": { "line": 1, "character": 11 },
                                    "end": { "line": 1, "character": 14 }
                                }
                            }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("$/cancelRequest") => {
                        // Send a late response for the cancelled request; must be ignored.
                        let cancelled_id = val["params"]["id"].clone();
                        let late = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": cancelled_id,
                            "result": { "isIncomplete": false, "items": [] }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&late).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("shutdown") => {
                        let ok = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("exit") => break,
                    _ => {}
                }
            }
        });

        let mut client = LspClient::new();
        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();
        assert!(matches!(
            ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LspEvent::Initialized { .. }
        ));
        assert_eq!(client.trigger_chars(), &[".", "->", "$"]);

        client.did_open(&file, "rust", "// Ελληνικά 🦀\nfn main() { foo(); }\n");
        let comp_id = client.request_completion(&file, 0, 13).unwrap();
        match ev_rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            LspEvent::CompletionResult {
                request_id,
                items,
                is_incomplete,
            } => {
                assert_eq!(request_id, comp_id);
                assert!(is_incomplete);
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].label, "alpha");
                assert_eq!(items[1].label, "zeta");
            }
            other => panic!("expected completion result, got {other:?}"),
        }

        let hover_id = client.request_hover(&file, 1, 3).unwrap();
        match ev_rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            LspEvent::HoverResult { request_id, info } => {
                assert_eq!(request_id, hover_id);
                let info = info.unwrap();
                assert_eq!(info.raw_markdown, "```rust\nfn foo()\n```\n\ndocs");
                assert_eq!(info.range.unwrap().start_character, 11);
            }
            other => panic!("expected hover result, got {other:?}"),
        }

        // Superseding/cancelling an in-flight completion sends $/cancelRequest.
        let cancelled_id = client.request_completion(&file, 1, 11).unwrap();
        client.cancel_request(cancelled_id);
        thread::sleep(Duration::from_millis(80));
        client.shutdown();
        server_thread.join().unwrap();

        let seen: Vec<serde_json::Value> = seen_rx.try_iter().collect();
        let cancel = seen
            .iter()
            .find(|v| v.get("method").and_then(|m| m.as_str()) == Some("$/cancelRequest"))
            .expect("missing $/cancelRequest notification");
        assert_eq!(cancel["params"]["id"], cancelled_id);
        // Late response for cancelled id must not surface as a CompletionResult.
        let events: Vec<LspEvent> = ev_rx.try_iter().collect();
        assert!(!events.iter().any(|e| matches!(
            e,
            LspEvent::CompletionResult { request_id, .. } if *request_id == cancelled_id
        )));

        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn capabilities_and_references_prepare_rename_rename_symbols_roundtrip() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();
        let (ev_tx, ev_rx) = mpsc::channel();
        let workspace = std::env::temp_dir();
        let file = workspace.join("lumen_lsp_m11_main.rs");
        let target = workspace.join("lumen_lsp_m11_target.rs");
        std::fs::write(&file, "// Ελληνικά 🦀\nfn main() { foo(); }\n").unwrap();
        std::fs::write(&target, "// Ελληνικά 🦀\nfn foo() {}\n").unwrap();
        let file_uri = path_to_uri(&file).unwrap();

        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": {
                    "capabilities": {
                        "positionEncoding": "utf-16",
                        "renameProvider": { "prepareProvider": true },
                        "documentSymbolProvider": true
                    }
                }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();
            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("textDocument/prepareRename") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": {
                                "range": {
                                    "start": { "line": 1, "character": 11 },
                                    "end": { "line": 1, "character": 14 }
                                },
                                "placeholder": "foo"
                            }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/rename") => {
                        assert_eq!(val["params"]["newName"], "bar");
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": {
                                "changes": {
                                    file_uri.as_str(): [{
                                        "range": {
                                            "start": { "line": 1, "character": 11 },
                                            "end": { "line": 1, "character": 14 }
                                        },
                                        "newText": "bar"
                                    }]
                                }
                            }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/documentSymbol") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "name": "Main",
                                "kind": 23,
                                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 1, "character": 0 } },
                                "selectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } },
                                "children": [{
                                    "name": "foo",
                                    "kind": 6,
                                    "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 20 } },
                                    "selectionRange": { "start": { "line": 1, "character": 11 }, "end": { "line": 1, "character": 14 } }
                                }]
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("shutdown") => {
                        let ok = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("exit") => break,
                    _ => {}
                }
            }
        });

        let mut client = LspClient::new();
        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();
        assert!(matches!(
            ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LspEvent::Initialized { .. }
        ));
        assert!(client.supports_rename());
        assert!(client.supports_prepare_rename());
        assert!(client.supports_document_symbols());

        client.did_open(&file, "rust", "// Ελληνικά 🦀\nfn main() { foo(); }\n");

        let prep_id = client.request_prepare_rename(&file, 1, 11).unwrap();
        let (range, placeholder, error) = recv_until(&ev_rx, |ev| match ev {
            LspEvent::PrepareRenameResult {
                request_id,
                range,
                placeholder,
                error,
            } if *request_id == prep_id => Some((*range, placeholder.clone(), error.clone())),
            _ => None,
        });
        assert!(error.is_none());
        assert_eq!(placeholder.as_deref(), Some("foo"));
        assert_eq!(range.unwrap().start_character, 11);

        let rename_id = client.request_rename(&file, 1, 11, "bar").unwrap();
        let (edits, unsupported, error) = recv_until(&ev_rx, |ev| match ev {
            LspEvent::RenameResult {
                request_id,
                edits_by_path,
                unsupported_ops,
                error,
            } if *request_id == rename_id => Some((
                edits_by_path.clone(),
                unsupported_ops.clone(),
                error.clone(),
            )),
            _ => None,
        });
        assert!(error.is_none());
        assert!(unsupported.is_empty());
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].1[0].new_text, "bar");

        let sym_id = client.request_document_symbols(&file).unwrap();
        let symbols = recv_until(&ev_rx, |ev| match ev {
            LspEvent::DocumentSymbolsResult {
                request_id,
                symbols,
                error,
            } if *request_id == sym_id => {
                assert!(error.is_none());
                Some(symbols.clone())
            }
            _ => None,
        });
        assert_eq!(symbols.len(), 2);
        assert_eq!(symbols[0].name, "Main");
        assert_eq!(symbols[1].container_name, "Main");
        assert_eq!(symbols[1].name, "foo");
        assert_eq!(symbols[1].kind_tag, "mt");

        client.shutdown();
        server_thread.join().unwrap();
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn rename_provider_boolean_true_does_not_enable_prepare() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();
        let (ev_tx, ev_rx) = mpsc::channel();
        let workspace = std::env::temp_dir();
        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": { "capabilities": { "renameProvider": true } }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();
            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("shutdown") => {
                        let ok = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("exit") => break,
                    _ => {}
                }
            }
        });
        let mut client = LspClient::new();
        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();
        assert!(matches!(
            ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LspEvent::Initialized { .. }
        ));
        assert!(client.supports_rename());
        assert!(!client.supports_prepare_rename());
        client.shutdown();
        server_thread.join().unwrap();
    }

    #[test]
    fn capabilities_code_actions_resolve_execute_and_formatting_timeout_roundtrip() {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();
        let (ev_tx, ev_rx) = mpsc::channel();
        let workspace = std::env::temp_dir();
        let file = workspace.join("lumen_lsp_m12.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": { "capabilities": {
                    "positionEncoding": "utf-16",
                    "codeActionProvider": { "resolveProvider": true },
                    "documentFormattingProvider": true,
                    "executeCommandProvider": { "commands": ["test.cmd"] }
                }}
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();
            let mut formatting_count = 0usize;
            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("textDocument/codeAction") => {
                        assert_eq!(val["params"]["range"]["start"]["line"], 0);
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [
                                { "title": "Run command", "command": "test.cmd", "arguments": [1] },
                                { "title": "Fix it", "kind": "quickfix", "isPreferred": true,
                                  "edit": { "changes": { "file:///tmp/x.rs": [] } } }
                            ]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("codeAction/resolve") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": {
                                "title": "Resolved",
                                "kind": "quickfix",
                                "edit": { "changes": { "file:///tmp/x.rs": [] } }
                            }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("workspace/executeCommand") => {
                        let resp = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/formatting") => {
                        formatting_count += 1;
                        if formatting_count == 1 {
                            // First request intentionally never replies -> timeout path.
                            continue;
                        }
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 2 } },
                                "newText": "fn"
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("shutdown") => {
                        let ok = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("exit") => break,
                    _ => {}
                }
            }
        });

        let mut client = LspClient::new();
        client
            .start_with_io(&workspace, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();
        assert!(matches!(
            ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LspEvent::Initialized { .. }
        ));
        assert!(client.supports_code_actions());
        assert!(client.code_action_resolve_provider());
        assert!(client.supports_formatting());
        assert!(client.supports_execute_command());

        client.did_open(&file, "rust", "fn main() {}\n");
        let ca_id = client
            .request_code_actions(&file, 0, 0, 0, 2, Vec::new())
            .unwrap();
        let actions = recv_until(&ev_rx, |ev| match ev {
            LspEvent::CodeActionsResult {
                request_id,
                actions,
                error,
            } if *request_id == ca_id => {
                assert!(error.is_none());
                Some(actions.clone())
            }
            _ => None,
        });
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].title, "Fix it");
        assert_eq!(actions[0].kind_tag, "fix");

        let resolve_id = client
            .request_resolve_code_action(serde_json::json!({"title": "Fixed"}))
            .unwrap();
        let resolved = recv_until(&ev_rx, |ev| match ev {
            LspEvent::CodeActionResolved {
                request_id,
                action,
                error,
            } if *request_id == resolve_id => {
                assert!(error.is_none());
                Some(action.clone())
            }
            _ => None,
        });
        assert_eq!(resolved.unwrap().title, "Resolved");

        let exec_id = client
            .request_execute_command("test.cmd", vec![serde_json::json!(1)])
            .unwrap();
        let ok = recv_until(&ev_rx, |ev| match ev {
            LspEvent::ExecuteCommandResult {
                request_id,
                ok,
                error,
            } if *request_id == exec_id => {
                assert!(error.is_none());
                Some(*ok)
            }
            _ => None,
        });
        assert!(ok);

        let fmt_timeout_id = client.request_formatting(&file, 4, true, 30).unwrap();
        let timed_out = recv_until(&ev_rx, |ev| match ev {
            LspEvent::FormatResult {
                request_id,
                timed_out,
                ..
            } if *request_id == fmt_timeout_id => Some(*timed_out),
            _ => None,
        });
        assert!(timed_out);

        let fmt_id = client.request_formatting(&file, 4, true, 1500).unwrap();
        let edits = recv_until(&ev_rx, |ev| match ev {
            LspEvent::FormatResult {
                request_id,
                edits,
                timed_out,
                error,
            } if *request_id == fmt_id => {
                assert!(!*timed_out);
                assert!(error.is_none());
                Some(edits.clone())
            }
            _ => None,
        });
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].new_text, "fn");

        client.shutdown();
        server_thread.join().unwrap();
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn bounded_hierarchy_cache_evicts_oldest_and_removes_by_path() {
        let mut cache = BoundedHierarchyCache::new(3);
        let a = PathBuf::from("/tmp/a.rs");
        let b = PathBuf::from("/tmp/b.rs");
        cache.insert((a.clone(), 1, 0), 10);
        cache.insert((a.clone(), 2, 0), 20);
        cache.insert((b.clone(), 3, 0), 30);
        // Updating existing key keeps count at 3 without evicting.
        cache.insert((a.clone(), 1, 0), 11);
        assert_eq!(cache.get(&(a.clone(), 1, 0)), Some(&11));
        assert_eq!(cache.get(&(a.clone(), 2, 0)), Some(&20));
        assert_eq!(cache.get(&(b.clone(), 3, 0)), Some(&30));

        // Inserting 4th distinct key evicts oldest ((a, 1, 0)).
        cache.insert((b.clone(), 4, 0), 40);
        assert_eq!(cache.get(&(a.clone(), 1, 0)), None);
        assert_eq!(cache.get(&(a.clone(), 2, 0)), Some(&20));
        assert_eq!(cache.get(&(b.clone(), 3, 0)), Some(&30));
        assert_eq!(cache.get(&(b.clone(), 4, 0)), Some(&40));

        // remove_path removes only entries for that path.
        cache.remove_path(&b);
        assert_eq!(cache.get(&(a.clone(), 2, 0)), Some(&20));
        assert_eq!(cache.get(&(b.clone(), 3, 0)), None);
        assert_eq!(cache.get(&(b, 4, 0)), None);
    }
}
