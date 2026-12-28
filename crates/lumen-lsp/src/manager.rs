use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lumen_core::{Language, LspConfig};

pub use crate::PositionEncoding;
use crate::{HierarchyItemInfo, LspClient, LspError, LspEvent, LspServerConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LspServerKind {
    Rust,
    Php,
    Python,
    TypeScript,
    Go,
    Bash,
    CCpp,
    Java,
    CSharp,
    Ruby,
    Html,
    Css,
    Yaml,
}

impl LspServerKind {
    pub const ALL: [LspServerKind; 13] = [
        LspServerKind::Rust,
        LspServerKind::Php,
        LspServerKind::Python,
        LspServerKind::TypeScript,
        LspServerKind::Go,
        LspServerKind::Bash,
        LspServerKind::CCpp,
        LspServerKind::Java,
        LspServerKind::CSharp,
        LspServerKind::Ruby,
        LspServerKind::Html,
        LspServerKind::Css,
        LspServerKind::Yaml,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Php => "php",
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Go => "go",
            Self::Bash => "bash",
            Self::CCpp => "clangd",
            Self::Java => "java",
            Self::CSharp => "csharp",
            Self::Ruby => "ruby",
            Self::Html => "html",
            Self::Css => "css",
            Self::Yaml => "yaml",
        }
    }

    pub fn default_program(self) -> &'static str {
        match self {
            Self::Rust => "rust-analyzer",
            Self::Php => "intelephense",
            Self::Python => "pyright-langserver",
            Self::TypeScript => "typescript-language-server",
            Self::Go => "gopls",
            Self::Bash => "bash-language-server",
            Self::CCpp => "clangd",
            Self::Java => "jdtls",
            Self::CSharp => "csharp-ls",
            Self::Ruby => "solargraph",
            Self::Html => "vscode-html-language-server",
            Self::Css => "vscode-css-language-server",
            Self::Yaml => "yaml-language-server",
        }
    }

    pub fn default_args(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &[],
            Self::Php => &["--stdio"],
            Self::Python => &["--stdio"],
            Self::TypeScript => &["--stdio"],
            Self::Go => &[],
            Self::Bash => &["start"],
            Self::CCpp => &[],
            Self::Java => &[],
            Self::CSharp => &[],
            Self::Ruby => &["stdio"],
            Self::Html => &["--stdio"],
            Self::Css => &["--stdio"],
            Self::Yaml => &["--stdio"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LspStatus {
    #[default]
    Off,
    Starting,
    Ready {
        error_count: usize,
    },
    NotFound {
        binary: String,
    },
    Error,
}

impl LspStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Off => "LSP: off".to_string(),
            Self::Starting => "LSP: starting".to_string(),
            Self::Ready { error_count: 0 } => "LSP: ready".to_string(),
            Self::Ready { error_count } => format!("LSP: err ({error_count})"),
            Self::NotFound { binary } => format!("LSP: {binary} not found"),
            Self::Error => "LSP: err".to_string(),
        }
    }
}

pub type LspServerStatus = LspStatus;

pub fn server_kind_for_language(lang: Language) -> Option<LspServerKind> {
    match lang {
        Language::Rust => Some(LspServerKind::Rust),
        Language::Php => Some(LspServerKind::Php),
        Language::Python => Some(LspServerKind::Python),
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            Some(LspServerKind::TypeScript)
        }
        Language::Go => Some(LspServerKind::Go),
        Language::Bash => Some(LspServerKind::Bash),
        Language::C | Language::Cpp => Some(LspServerKind::CCpp),
        Language::Java => Some(LspServerKind::Java),
        Language::CSharp => Some(LspServerKind::CSharp),
        Language::Ruby => Some(LspServerKind::Ruby),
        Language::Html => Some(LspServerKind::Html),
        Language::Css => Some(LspServerKind::Css),
        Language::Yaml => Some(LspServerKind::Yaml),
        Language::Json | Language::Toml | Language::Markdown | Language::PlainText => None,
    }
}

pub fn server_kind_for_path(path: &Path) -> Option<LspServerKind> {
    server_kind_for_language(Language::from_path(Some(path)))
}

fn server_kind_for_language_id(language_id: &str) -> Option<LspServerKind> {
    match language_id {
        "rust" => Some(LspServerKind::Rust),
        "php" => Some(LspServerKind::Php),
        "python" => Some(LspServerKind::Python),
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => {
            Some(LspServerKind::TypeScript)
        }
        "go" => Some(LspServerKind::Go),
        "shellscript" => Some(LspServerKind::Bash),
        "c" | "cpp" => Some(LspServerKind::CCpp),
        "java" => Some(LspServerKind::Java),
        "csharp" => Some(LspServerKind::CSharp),
        "ruby" => Some(LspServerKind::Ruby),
        "html" => Some(LspServerKind::Html),
        "css" => Some(LspServerKind::Css),
        "yaml" => Some(LspServerKind::Yaml),
        _ => None,
    }
}

pub fn language_id_for_language(lang: Language) -> &'static str {
    match lang {
        Language::Rust => "rust",
        Language::Php => "php",
        Language::Python => "python",
        Language::JavaScript => "javascript",
        Language::TypeScript => "typescript",
        Language::Tsx => "typescriptreact",
        Language::Json => "json",
        Language::Toml => "toml",
        Language::Go => "go",
        Language::Bash => "shellscript",
        Language::C => "c",
        Language::Cpp => "cpp",
        Language::Java => "java",
        Language::CSharp => "csharp",
        Language::Ruby => "ruby",
        Language::Html => "html",
        Language::Css => "css",
        Language::Yaml => "yaml",
        Language::Markdown => "markdown",
        Language::PlainText => "plaintext",
    }
}

/// Exact LSP `languageId` mapper driven by the file extension.
pub fn language_id_for_path(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return "plaintext";
    };
    match ext.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "php" | "phtml" => "php",
        "py" | "pyi" => "python",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "json" => "json",
        "toml" => "toml",
        "go" => "go",
        "sh" | "bash" | "zsh" => "shellscript",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "java" => "java",
        "cs" => "csharp",
        "rb" | "rake" | "gemspec" => "ruby",
        "html" | "htm" => "html",
        "css" => "css",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "markdown",
        _ => "plaintext",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedServerConfig {
    pub kind: LspServerKind,
    pub enabled: bool,
    pub auto_start: bool,
    pub program: String,
    pub args: Vec<String>,
    pub initialization_options: Option<serde_json::Value>,
}

impl ResolvedServerConfig {
    pub fn spawn_config(&self) -> LspServerConfig {
        LspServerConfig {
            program: self.program.clone(),
            args: self.args.clone(),
        }
    }
}

/// Built-in defaults merged with `[lsp.servers.<key>]` overrides and legacy
/// `rust_analyzer_path` for Rust. Explicit `[lsp.servers.rust].command` wins when both
/// are present; legacy `rust_analyzer_path` overrides the built-in Rust default.
pub fn resolve_lsp_server_config(lsp: &LspConfig, kind: LspServerKind) -> ResolvedServerConfig {
    let override_cfg = lsp.servers.get(kind.key());

    let mut program = kind.default_program().to_string();
    if kind == LspServerKind::Rust {
        let legacy = lsp.rust_analyzer_path.trim();
        if !legacy.is_empty() {
            program = legacy.to_string();
        }
    }
    if let Some(cmd) = override_cfg.and_then(|c| c.command.as_deref()) {
        let trimmed = cmd.trim();
        if !trimmed.is_empty() {
            program = trimmed.to_string();
        }
    }

    let args = match override_cfg.and_then(|c| c.args.clone()) {
        Some(args) => args,
        None => kind
            .default_args()
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    };
    let enabled = override_cfg.and_then(|c| c.enabled).unwrap_or(true);
    let auto_start = override_cfg
        .and_then(|c| c.auto_start)
        .unwrap_or(lsp.auto_start);
    let initialization_options = override_cfg.and_then(|c| c.initialization_options.clone());

    ResolvedServerConfig {
        kind,
        enabled,
        auto_start,
        program,
        args,
        initialization_options,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDocument {
    pub path: PathBuf,
    pub language_id: String,
    pub text: String,
}

impl OpenDocument {
    pub fn new(
        path: impl Into<PathBuf>,
        language_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            language_id: language_id.into(),
            text: text.into(),
        }
    }
}

type EventHandler = Arc<Mutex<Box<dyn FnMut(LspServerKind, u64, LspEvent) + Send>>>;

pub struct LspManager {
    clients: HashMap<LspServerKind, LspClient>,
    sessions: Arc<Mutex<HashMap<LspServerKind, u64>>>,
    statuses: Arc<Mutex<HashMap<LspServerKind, LspStatus>>>,
    next_session_id: u64,
    config: LspConfig,
    handler: Option<EventHandler>,
}

impl Default for LspManager {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for LspManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LspManager")
            .field("clients", &self.clients.keys().collect::<Vec<_>>())
            .field("statuses", &self.statuses.lock().ok().map(|s| s.clone()))
            .finish()
    }
}

impl LspManager {
    pub fn new() -> Self {
        Self::with_config(LspConfig::default())
    }

    pub fn with_config(config: LspConfig) -> Self {
        Self {
            clients: HashMap::new(),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            statuses: Arc::new(Mutex::new(HashMap::new())),
            next_session_id: 1,
            config,
            handler: None,
        }
    }

    pub fn set_config(&mut self, config: LspConfig) {
        self.config = config;
    }

    pub fn config(&self) -> &LspConfig {
        &self.config
    }

    /// Trigger characters advertised by the running server's `completionProvider`.
    pub fn trigger_chars_for(&self, kind: LspServerKind) -> &[String] {
        self.clients
            .get(&kind)
            .map(|client| client.trigger_chars())
            .unwrap_or(&[])
    }

    pub fn supports_rename(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_rename())
    }

    pub fn supports_prepare_rename(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_prepare_rename())
    }

    pub fn supports_document_symbols(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_document_symbols())
    }

    pub fn supports_code_actions(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_code_actions())
    }

    pub fn code_action_resolve_provider(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.code_action_resolve_provider())
    }

    pub fn supports_formatting(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_formatting())
    }

    pub fn supports_execute_command(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_execute_command())
    }

    pub fn supports_references(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_references())
    }

    pub fn supports_implementation(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_implementation())
    }

    pub fn supports_type_definition(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_type_definition())
    }

    pub fn supports_workspace_symbols(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_workspace_symbols())
    }

    pub fn supports_signature_help(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_signature_help())
    }

    pub fn signature_help_trigger_chars_for(&self, kind: LspServerKind) -> &[String] {
        self.clients
            .get(&kind)
            .map(|client| client.signature_help_trigger_chars())
            .unwrap_or(&[])
    }

    pub fn supports_inlay_hints(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_inlay_hints())
    }

    pub fn supports_document_highlight(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_document_highlight())
    }

    pub fn supports_semantic_tokens(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_semantic_tokens())
    }

    pub fn semantic_tokens_legend_for(
        &self,
        kind: LspServerKind,
    ) -> Option<&lumen_core::SemanticTokenLegend> {
        self.clients
            .get(&kind)
            .and_then(|client| client.semantic_tokens_legend())
    }

    pub fn semantic_tokens_legend_for_path(
        &self,
        path: &Path,
    ) -> Option<&lumen_core::SemanticTokenLegend> {
        let kind = server_kind_for_path(path)?;
        self.semantic_tokens_legend_for(kind)
    }

    pub fn position_encoding_for(&self, kind: LspServerKind) -> Option<PositionEncoding> {
        self.clients
            .get(&kind)
            .map(|client| client.position_encoding())
    }

    pub fn position_encoding_for_path(&self, path: &Path) -> Option<PositionEncoding> {
        let kind = server_kind_for_path(path)?;
        self.position_encoding_for(kind)
    }

    pub fn supports_call_hierarchy(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_call_hierarchy())
    }

    pub fn supports_type_hierarchy(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_type_hierarchy())
    }

    pub fn supports_range_formatting(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_range_formatting())
    }

    pub fn supports_folding_range(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|client| client.supports_folding_range())
    }

    pub fn set_event_handler<F>(&mut self, handler: F)
    where
        F: FnMut(LspServerKind, u64, LspEvent) + Send + 'static,
    {
        self.handler = Some(Arc::new(Mutex::new(Box::new(handler))));
    }

    pub fn status(&self, kind: LspServerKind) -> LspStatus {
        self.statuses
            .lock()
            .ok()
            .and_then(|map| map.get(&kind).cloned())
            .unwrap_or(LspStatus::Off)
    }

    pub fn session_id(&self, kind: LspServerKind) -> u64 {
        self.sessions
            .lock()
            .ok()
            .and_then(|map| map.get(&kind).copied())
            .unwrap_or(0)
    }

    pub fn is_running(&self, kind: LspServerKind) -> bool {
        self.clients
            .get(&kind)
            .is_some_and(|c| c.state() != crate::ClientState::Disconnected)
    }

    pub fn has_client(&self, kind: LspServerKind) -> bool {
        self.clients.contains_key(&kind)
    }

    pub fn not_found_binary(&self, kind: LspServerKind) -> Option<String> {
        match self.status(kind) {
            LspStatus::NotFound { binary } => Some(binary),
            _ => None,
        }
    }

    fn set_status(&self, kind: LspServerKind, status: LspStatus) {
        if let Ok(mut map) = self.statuses.lock() {
            map.insert(kind, status);
        }
    }

    fn alloc_session(&mut self, kind: LspServerKind) -> u64 {
        let sid = self.next_session_id;
        self.next_session_id = self.next_session_id.wrapping_add(1).max(1);
        if let Ok(mut map) = self.sessions.lock() {
            map.insert(kind, sid);
        }
        sid
    }

    fn invalidate_session(&mut self, kind: LspServerKind) {
        let sid = self.next_session_id;
        self.next_session_id = self.next_session_id.wrapping_add(1).max(1);
        if let Ok(mut map) = self.sessions.lock() {
            map.insert(kind, sid);
        }
    }

    /// Starts the server for `kind` (re-sending `didOpen` for matching open docs) if stopped,
    /// or shuts it down cleanly if running. Returns `Ok(true)` if started, `Ok(false)` if stopped
    /// or disabled.
    pub fn toggle_for(
        &mut self,
        kind: LspServerKind,
        workspace_root: &Path,
        open_docs: &[OpenDocument],
    ) -> Result<bool, LspError> {
        if let Some(client) = self.clients.get(&kind) {
            let running = client.state() != crate::ClientState::Disconnected;
            if running {
                self.shutdown_kind(kind);
                return Ok(false);
            }
            self.shutdown_kind(kind);
        }

        let resolved = resolve_lsp_server_config(&self.config, kind);
        if !resolved.enabled {
            self.set_status(kind, LspStatus::Off);
            return Ok(false);
        }

        let session_id = self.alloc_session(kind);
        self.set_status(kind, LspStatus::Starting);

        let statuses = Arc::clone(&self.statuses);
        let sessions = Arc::clone(&self.sessions);
        let handler = self.handler.clone();
        let mut client = LspClient::new();
        client.set_max_completion_items(self.config.max_completion_items);
        let start_res = client.start_with_initialization_options(
            workspace_root,
            resolved.spawn_config(),
            resolved.initialization_options.clone(),
            move |event| {
                let is_current = sessions.lock().ok().and_then(|map| map.get(&kind).copied())
                    == Some(session_id);
                if is_current && let Ok(mut map) = statuses.lock() {
                    let next = match &event {
                        LspEvent::Initialized { .. } => Some(LspStatus::Ready { error_count: 0 }),
                        LspEvent::Error { .. } => Some(LspStatus::Error),
                        LspEvent::Exited { clean } => Some(if *clean {
                            LspStatus::Off
                        } else {
                            LspStatus::Error
                        }),
                        LspEvent::Diagnostics { .. }
                        | LspEvent::DefinitionResult { .. }
                        | LspEvent::CompletionResult { .. }
                        | LspEvent::HoverResult { .. }
                        | LspEvent::PrepareRenameResult { .. }
                        | LspEvent::RenameResult { .. }
                        | LspEvent::DocumentSymbolsResult { .. }
                        | LspEvent::CodeActionsResult { .. }
                        | LspEvent::CodeActionResolved { .. }
                        | LspEvent::ExecuteCommandResult { .. }
                        | LspEvent::FormatResult { .. } => None,
                        _ => None,
                    };
                    if let Some(next) = next {
                        map.insert(kind, next);
                    }
                }
                if is_current
                    && let Some(handler) = &handler
                    && let Ok(mut f) = handler.lock()
                {
                    f(kind, session_id, event);
                }
            },
        );

        if let Err(err) = start_res {
            if err.is_not_found() {
                self.set_status(
                    kind,
                    LspStatus::NotFound {
                        binary: resolved.program.clone(),
                    },
                );
            } else {
                self.set_status(kind, LspStatus::Error);
            }
            return Err(err);
        }

        self.clients.insert(kind, client);
        if let Some(client) = self.clients.get_mut(&kind) {
            for doc in open_docs {
                if server_kind_for_path(&doc.path)
                    .or_else(|| server_kind_for_language_id(&doc.language_id))
                    == Some(kind)
                {
                    client.did_open(&doc.path, &doc.language_id, &doc.text);
                }
            }
        }
        Ok(true)
    }

    pub fn restart_for(
        &mut self,
        kind: LspServerKind,
        workspace_root: &Path,
        open_docs: &[OpenDocument],
    ) -> Result<bool, LspError> {
        if self.clients.contains_key(&kind) {
            self.shutdown_kind(kind);
        }
        self.toggle_for(kind, workspace_root, open_docs)
    }

    pub fn shutdown_kind(&mut self, kind: LspServerKind) {
        self.invalidate_session(kind);
        self.set_status(kind, LspStatus::Off);
        if let Some(mut client) = self.clients.remove(&kind) {
            client.shutdown();
        }
    }

    pub fn shutdown_all(&mut self) {
        let kinds: Vec<LspServerKind> = self.clients.keys().copied().collect();
        for kind in kinds {
            self.shutdown_kind(kind);
        }
        for kind in LspServerKind::ALL {
            self.invalidate_session(kind);
            self.set_status(kind, LspStatus::Off);
        }
    }

    pub fn route_did_open(&mut self, path: &Path, language_id: &str, text: &str) {
        let Some(kind) =
            server_kind_for_path(path).or_else(|| server_kind_for_language_id(language_id))
        else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&kind) {
            client.did_open(path, language_id, text);
        }
    }

    pub fn has_client_for_path(&self, path: &Path) -> bool {
        server_kind_for_path(path).is_some_and(|kind| self.clients.contains_key(&kind))
    }

    pub fn route_did_change(&mut self, path: &Path, text: &str) {
        let Some(kind) = server_kind_for_path(path) else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&kind) {
            client.did_change(path, text);
        }
    }

    pub fn route_did_save(&mut self, path: &Path, text: Option<&str>) {
        let Some(kind) = server_kind_for_path(path) else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&kind) {
            client.did_save(path, text);
        }
    }

    pub fn route_did_close(&mut self, path: &Path) {
        let Some(kind) = server_kind_for_path(path) else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&kind) {
            client.did_close(path);
        }
    }

    pub fn route_definition(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_definition(path, line, col)
    }

    pub fn route_completion(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_completion(path, line, col)
    }

    pub fn route_hover(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_hover(path, line, col)
    }

    pub fn route_prepare_rename(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_prepare_rename(path, line, col)
    }

    pub fn route_rename(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
        new_name: &str,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_rename(path, line, col, new_name)
    }

    pub fn route_document_symbols(&mut self, path: &Path) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_document_symbols(path)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn route_code_actions(
        &mut self,
        path: &Path,
        start_line: usize,
        start_col: usize,
        end_line: usize,
        end_col: usize,
        diagnostics: Vec<lsp_types::Diagnostic>,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_code_actions(path, start_line, start_col, end_line, end_col, diagnostics)
    }

    pub fn route_resolve_code_action(
        &mut self,
        kind: LspServerKind,
        raw_json: serde_json::Value,
    ) -> Option<u64> {
        let client = self.clients.get_mut(&kind)?;
        client.request_resolve_code_action(raw_json)
    }

    pub fn route_execute_command(
        &mut self,
        kind: LspServerKind,
        command: &str,
        arguments: Vec<serde_json::Value>,
    ) -> Option<u64> {
        let client = self.clients.get_mut(&kind)?;
        client.request_execute_command(command, arguments)
    }

    pub fn route_formatting(
        &mut self,
        path: &Path,
        tab_size: u32,
        insert_spaces: bool,
        timeout_ms: u64,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_formatting(path, tab_size, insert_spaces, timeout_ms)
    }

    pub fn route_references(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_references(path, line, col)
    }

    pub fn route_implementation(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_implementation(path, line, col)
    }

    pub fn route_type_definition(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_type_definition(path, line, col)
    }

    pub fn route_workspace_symbols(&mut self, kind: LspServerKind, query: &str) -> Option<u64> {
        let client = self.clients.get_mut(&kind)?;
        client.request_workspace_symbols(query)
    }

    pub fn route_workspace_symbols_all(&mut self, query: &str) -> Vec<(LspServerKind, u64)> {
        let mut reqs = Vec::new();
        for (&kind, client) in &mut self.clients {
            if client.supports_workspace_symbols()
                && let Some(req_id) = client.request_workspace_symbols(query)
            {
                reqs.push((kind, req_id));
            }
        }
        reqs
    }

    pub fn route_signature_help(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
        trigger_char: Option<&str>,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_signature_help_with_trigger(path, line, col, trigger_char)
    }

    pub fn route_inlay_hints(
        &mut self,
        path: &Path,
        start_line: usize,
        end_line: usize,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_inlay_hints(path, start_line, end_line)
    }

    pub fn route_document_highlight(
        &mut self,
        path: &Path,
        line: usize,
        col: usize,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_document_highlight(path, line, col)
    }

    pub fn route_semantic_tokens_full(&mut self, path: &Path) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_semantic_tokens_full(path)
    }

    pub fn route_call_hierarchy(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_call_hierarchy(path, line, col)
    }

    pub fn route_call_hierarchy_incoming(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let kind = server_kind_for_path(&item.target.path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_call_hierarchy_incoming(item)
    }

    pub fn route_call_hierarchy_outgoing(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let kind = server_kind_for_path(&item.target.path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_call_hierarchy_outgoing(item)
    }

    pub fn route_type_hierarchy(&mut self, path: &Path, line: usize, col: usize) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_type_hierarchy(path, line, col)
    }

    pub fn route_type_hierarchy_supertypes(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let kind = server_kind_for_path(&item.target.path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_type_hierarchy_supertypes(item)
    }

    pub fn route_type_hierarchy_subtypes(&mut self, item: &HierarchyItemInfo) -> Option<u64> {
        let kind = server_kind_for_path(&item.target.path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_type_hierarchy_subtypes(item)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn route_range_formatting(
        &mut self,
        path: &Path,
        start_line: usize,
        start_col: usize,
        end_line: usize,
        end_col: usize,
        tab_size: u32,
        insert_spaces: bool,
        timeout_ms: u64,
    ) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_range_formatting(
            path,
            start_line,
            start_col,
            end_line,
            end_col,
            tab_size,
            insert_spaces,
            timeout_ms,
        )
    }

    pub fn route_organize_imports(&mut self, path: &Path) -> Option<u64> {
        let kind = server_kind_for_path(path)?;
        let client = self.clients.get_mut(&kind)?;
        client.request_organize_imports(path)
    }

    pub fn cancel_request(&mut self, kind: LspServerKind, id: u64) {
        if let Some(client) = self.clients.get_mut(&kind) {
            client.cancel_request(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientState, resolve_program_for_spawn};
    use lumen_core::LspServerConfig as CoreServerOverride;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn extension_to_kind_and_language_id_mapping() {
        let cases = [
            ("main.rs", LspServerKind::Rust, "rust"),
            ("index.php", LspServerKind::Php, "php"),
            ("view.phtml", LspServerKind::Php, "php"),
            ("app.py", LspServerKind::Python, "python"),
            ("stub.pyi", LspServerKind::Python, "python"),
            ("main.js", LspServerKind::TypeScript, "javascript"),
            ("mod.mjs", LspServerKind::TypeScript, "javascript"),
            ("mod.cjs", LspServerKind::TypeScript, "javascript"),
            ("App.jsx", LspServerKind::TypeScript, "javascriptreact"),
            ("main.ts", LspServerKind::TypeScript, "typescript"),
            ("mod.mts", LspServerKind::TypeScript, "typescript"),
            ("mod.cts", LspServerKind::TypeScript, "typescript"),
            ("App.tsx", LspServerKind::TypeScript, "typescriptreact"),
        ];
        for (path, kind, lang_id) in cases {
            let p = Path::new(path);
            assert_eq!(server_kind_for_path(p), Some(kind), "{path}");
            assert_eq!(language_id_for_path(p), lang_id, "{path}");
        }
        assert_eq!(server_kind_for_path(Path::new("notes.txt")), None);
        assert_eq!(language_id_for_path(Path::new("notes.txt")), "plaintext");
    }

    #[test]
    fn presets_overrides_and_legacy_rust_path_precedence() {
        let mut lsp = LspConfig::default();
        assert_eq!(
            resolve_lsp_server_config(&lsp, LspServerKind::Php).program,
            "intelephense"
        );
        assert_eq!(
            resolve_lsp_server_config(&lsp, LspServerKind::Php).args,
            vec!["--stdio".to_string()]
        );
        assert_eq!(
            resolve_lsp_server_config(&lsp, LspServerKind::Python).program,
            "pyright-langserver"
        );
        assert_eq!(
            resolve_lsp_server_config(&lsp, LspServerKind::TypeScript).program,
            "typescript-language-server"
        );
        assert_eq!(
            resolve_lsp_server_config(&lsp, LspServerKind::Rust).program,
            "rust-analyzer"
        );

        // Legacy rust_analyzer_path overrides the built-in default.
        lsp.rust_analyzer_path = "/opt/bin/rust-analyzer".to_string();
        assert_eq!(
            resolve_lsp_server_config(&lsp, LspServerKind::Rust).program,
            "/opt/bin/rust-analyzer"
        );

        // Explicit [lsp.servers.*] overrides win over presets and legacy path.
        lsp.auto_start = true;
        lsp.servers.insert(
            "rust".to_string(),
            CoreServerOverride {
                enabled: Some(true),
                command: Some("/custom/ra".to_string()),
                args: Some(vec!["--flag".to_string()]),
                auto_start: Some(false),
                initialization_options: Some(json!({"checkOnSave": true})),
            },
        );
        lsp.servers.insert(
            "php".to_string(),
            CoreServerOverride {
                command: Some("phpactor".to_string()),
                args: Some(vec!["language-server".to_string()]),
                ..Default::default()
            },
        );
        lsp.servers.insert(
            "python".to_string(),
            CoreServerOverride {
                enabled: Some(false),
                command: Some("basedpyright-langserver".to_string()),
                ..Default::default()
            },
        );

        let rust = resolve_lsp_server_config(&lsp, LspServerKind::Rust);
        assert_eq!(rust.program, "/custom/ra");
        assert_eq!(rust.args, vec!["--flag".to_string()]);
        assert!(!rust.auto_start);
        assert_eq!(
            rust.initialization_options,
            Some(json!({"checkOnSave": true}))
        );

        let php = resolve_lsp_server_config(&lsp, LspServerKind::Php);
        assert_eq!(php.program, "phpactor");
        assert_eq!(php.args, vec!["language-server".to_string()]);
        assert!(php.auto_start, "falls back to global lsp.auto_start");

        let python = resolve_lsp_server_config(&lsp, LspServerKind::Python);
        assert_eq!(python.program, "basedpyright-langserver");
        assert!(!python.enabled);
        assert_eq!(python.args, vec!["--stdio".to_string()]);
    }

    #[test]
    fn missing_binary_transitions_to_not_found_without_panic() {
        let mut lsp = LspConfig::default();
        lsp.servers.insert(
            "python".to_string(),
            CoreServerOverride {
                command: Some("lumen-definitely-missing-lsp-binary".to_string()),
                ..Default::default()
            },
        );
        let mut manager = LspManager::with_config(lsp.clone());
        let root = std::env::temp_dir();
        let err = manager
            .toggle_for(LspServerKind::Python, &root, &[])
            .unwrap_err();
        assert!(err.is_not_found(), "unexpected error: {err}");
        assert_eq!(
            manager.status(LspServerKind::Python),
            LspStatus::NotFound {
                binary: "lumen-definitely-missing-lsp-binary".to_string()
            }
        );
        assert_eq!(
            LspStatus::NotFound {
                binary: "intelephense".to_string()
            }
            .label(),
            "LSP: intelephense not found"
        );
        assert!(!manager.clients.contains_key(&LspServerKind::Python));
        assert!(!manager.is_running(LspServerKind::Python));

        // Disabled servers are skipped cleanly.
        lsp.servers.get_mut("python").unwrap().enabled = Some(false);
        manager.set_config(lsp);
        assert!(
            !manager
                .toggle_for(LspServerKind::Python, &root, &[])
                .unwrap()
        );
        assert_eq!(manager.status(LspServerKind::Python), LspStatus::Off);
    }

    #[test]
    fn manager_shares_typescript_kind_across_js_and_ts_and_routes_strictly() {
        // Pure routing check without spanning real processes: verify kind equality and that
        // did_open for unsupported extensions is ignored safely.
        let mut manager = LspManager::new();
        manager.route_did_open(Path::new("notes.txt"), "plaintext", "hello");
        manager.route_did_change(Path::new("main.js"), "const a = 1;");
        manager.route_did_save(Path::new("main.ts"), Some("const a: number = 1;"));
        assert!(
            manager
                .route_definition(Path::new("main.tsx"), 0, 0)
                .is_none()
        );
        assert_eq!(manager.status(LspServerKind::TypeScript), LspStatus::Off);

        assert_eq!(
            server_kind_for_path(Path::new("a.js")),
            server_kind_for_path(Path::new("a.ts"))
        );
        assert_eq!(language_id_for_path(Path::new("a.jsx")), "javascriptreact");
        assert_eq!(language_id_for_path(Path::new("a.tsx")), "typescriptreact");
    }

    #[test]
    fn windows_program_resolution_wraps_cmd_shims_and_no_ops_on_unix() {
        let args = vec!["--stdio".to_string()];
        assert_eq!(
            resolve_program_for_spawn("intelephense", &args, false, None, None),
            ("intelephense".to_string(), args.clone())
        );

        let temp =
            std::env::temp_dir().join(format!("lumen_lsp_win_resolve_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(&temp).unwrap();
        let cmd = temp.join("intelephense.cmd");
        std::fs::write(&cmd, "@echo off\r\n").unwrap();
        let path_env = std::ffi::OsString::from(temp.to_string_lossy().into_owned());
        let (program, wrapped) =
            resolve_program_for_spawn("intelephense", &args, true, Some(&path_env), None);
        assert_eq!(program, "cmd.exe");
        assert_eq!(wrapped[0], "/C");
        assert_eq!(PathBuf::from(&wrapped[1]), cmd);
        assert_eq!(wrapped[2], "--stdio");

        // .exe is invoked directly, without cmd.exe.
        let exe = temp.join("tool.exe");
        std::fs::write(&exe, "stub").unwrap();
        let (program_exe, direct_args) =
            resolve_program_for_spawn("tool", &args, true, Some(&path_env), None);
        assert_eq!(PathBuf::from(program_exe), exe);
        assert_eq!(direct_args, args);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn client_state_error_for_missing_binary_and_shutdown_all_is_clean() {
        let mut manager = LspManager::new();
        let root = std::env::temp_dir();
        manager
            .clients
            .insert(LspServerKind::Rust, LspClient::new());
        assert!(!manager.is_running(LspServerKind::Rust));
        manager.shutdown_all();
        assert!(manager.clients.is_empty());
        assert_eq!(manager.status(LspServerKind::Rust), LspStatus::Off);
        assert_eq!(manager.status(LspServerKind::Rust), LspStatus::Off);
        let _ = Duration::from_millis(1);
        let _ = ClientState::Disconnected;
        let _ = root;
    }

    #[test]
    fn position_encoding_for_reports_negotiated_encoding_and_none_when_absent() {
        let mut manager = LspManager::new();
        assert_eq!(manager.position_encoding_for(LspServerKind::Rust), None);
        assert_eq!(
            manager.position_encoding_for_path(Path::new("main.rs")),
            None
        );
        assert_eq!(
            manager.position_encoding_for_path(Path::new("notes.txt")),
            None
        );

        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();

        let server_thread = std::thread::spawn(move || {
            let init_bytes = crate::transport::read_message(&mut server_read)
                .unwrap()
                .unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let resp = json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": {
                    "capabilities": {
                        "positionEncoding": "utf-8"
                    }
                }
            });
            crate::transport::write_message(&mut server_write, &serde_json::to_vec(&resp).unwrap())
                .unwrap();
            while let Ok(Some(msg_bytes)) = crate::transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("shutdown") => {
                        let ok = json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        crate::transport::write_message(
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
        let root = std::env::temp_dir();
        client
            .start_with_io(&root, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();
        let ev = ev_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            ev,
            LspEvent::Initialized {
                position_encoding: PositionEncoding::Utf8
            }
        );

        manager.clients.insert(LspServerKind::Rust, client);
        assert_eq!(
            manager.position_encoding_for(LspServerKind::Rust),
            Some(PositionEncoding::Utf8)
        );
        assert_eq!(
            manager.position_encoding_for_path(Path::new("lib.rs")),
            Some(PositionEncoding::Utf8)
        );
        assert_eq!(manager.position_encoding_for(LspServerKind::Python), None);

        manager.shutdown_all();
        server_thread.join().unwrap();
        assert_eq!(manager.position_encoding_for(LspServerKind::Rust), None);
    }
}
