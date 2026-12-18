use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_core::{
    BufferId, BufferManager, CommandId, DEFAULT_MAX_PER_FILE, DiagnosticStore, DiffMarkers,
    Document, FileSearchGroup, FileTree, GitHeadStatus, LumenConfig, MatchSpan, NavLocation,
    NavigationHistory, OutlineSymbol, PaneState, PaneViewState, SavedLayout, SavedPane,
    SavedViewState, SearchHit, SearchOptions, Selection, SessionState, SplitAxis, SyntaxHighlighter,
    Utf16TextEdit, WorkspaceIndex, WorkspaceLayoutState, apply_utf16_edits_to_str,
    char_col_to_utf16, compute_line_diff_guarded, delete_session, detect_git_branch,
    load_session, make_line_preview, normalize_path, parse_hover_markdown,
    run_project_search_with_progress, save_session, strip_lsp_snippet, utf16_to_char_col,
};
use lumen_lsp::{
    lsp_types, CodeActionItem, CommandDto, CompletionCandidate, HoverInfo, LspEvent, LspManager,
    LspServerKind, OpenDocument, RangeDto, ReferenceLocation, language_id_for_path,
    resolve_lsp_server_config, server_kind_for_language, server_kind_for_path,
};
use lumen_term::TerminalSession;
use lumen_ui::code_action_popup::CodeActionPopupState;
use lumen_ui::completion_popup::{CompletionPopupLayout, CompletionPopupState};
use lumen_ui::editor_view::{EditorView, FocusTarget, LayoutMetrics, LspStatus, PaneRect, TOP_PAD_LOGICAL};
use lumen_ui::hover_tooltip::{
    HoverDiagnosticHeader, HoverTooltipLayout, HoverTooltipState,
};
use lumen_ui::palette::{PaletteAction, PaletteMode, PaletteState};
use lumen_ui::rename_popup::{RenamePopupLayout, RenamePopupState};
use lumen_ui::project_search_ui::{
    ProjectSearchAction, ProjectSearchHitTarget, ProjectSearchLayout, ProjectSearchPanelState,
    SidebarMode, SidebarModeSwitcherLayout,
};
use lumen_ui::search_overlay::{SearchOverlayAction, SearchOverlayState};
use lumen_ui::sidebar::{SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout};
use lumen_ui::tabs::TabBarLayout;
use lumen_ui::terminal_view::{
    TerminalGridMetrics, TerminalSelection, is_terminal_toggle_shortcut, winit_key_to_term_bytes,
};
use lumen_ui::theme::ResolvedTheme;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::renderer::{GpuRenderer, PaneRenderInput, RenderOutcome, TerminalRenderInput};

const MAX_RECOVERY_REDRAWS: u8 = 2;
const SEARCH_DEBOUNCE_DURATION: Duration = Duration::from_millis(150);

#[derive(Debug, Clone)]
struct StatusFlash {
    message: String,
    expires_at: Instant,
    is_error: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum LumenEvent {
    Lsp {
        kind: LspServerKind,
        session_id: u64,
        event: LspEvent,
    },
    CompletionResult {
        generation: u64,
        buffer_id: BufferId,
        items: Vec<CompletionCandidate>,
        is_incomplete: bool,
    },
    HoverResult {
        generation: u64,
        buffer_id: BufferId,
        line: usize,
        col: usize,
        info: Option<HoverInfo>,
    },
    CompletionDwell {
        generation: u64,
        kind: LspServerKind,
        path: PathBuf,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col: usize,
    },
    HoverDwell {
        generation: u64,
        kind: LspServerKind,
        path: PathBuf,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col: usize,
    },
    ProjectSearchProgress {
        generation: u64,
        groups: Vec<FileSearchGroup>,
        done: bool,
        truncated: bool,
        error: Option<String>,
    },
    ReferencesResult {
        generation: u64,
        buffer_id: BufferId,
        locations: Vec<ReferenceLocation>,
        error: Option<String>,
    },
    PrepareRenameResult {
        generation: u64,
        buffer_id: BufferId,
        range: Option<RangeDto>,
        placeholder: Option<String>,
        error: Option<String>,
    },
    RenameResult {
        generation: u64,
        buffer_id: BufferId,
        new_name: String,
        edits_by_path: Vec<(PathBuf, Vec<Utf16TextEdit>)>,
        unsupported_ops: Vec<String>,
        error: Option<String>,
    },
    DocumentSymbolsResult {
        generation: u64,
        buffer_id: BufferId,
        symbols: Vec<OutlineSymbol>,
        error: Option<String>,
    },
    CodeActionsResult {
        generation: u64,
        buffer_id: BufferId,
        actions: Vec<CodeActionItem>,
        error: Option<String>,
    },
    CodeActionResolved {
        generation: u64,
        buffer_id: BufferId,
        action: Option<CodeActionItem>,
        error: Option<String>,
    },
    ExecuteCommandResult {
        generation: u64,
        ok: bool,
        error: Option<String>,
    },
    FormatResult {
        generation: u64,
        buffer_id: BufferId,
        doc_revision: usize,
        edits: Vec<Utf16TextEdit>,
        save_after: bool,
        timed_out: bool,
        error: Option<String>,
    },
    TerminalOutput,
    TerminalExited {
        exit_code: Option<u32>,
    },
    GitHeadLoaded {
        buffer_id: BufferId,
        path: PathBuf,
        generation: u64,
        head_text: Option<String>,
        is_untracked: bool,
    },
}

#[derive(Debug, Clone)]
struct SearchRequest {
    generation: u64,
    root: PathBuf,
    options: SearchOptions,
}

#[derive(Debug, Clone, Default)]
struct BufferGitDiffState {
    generation: u64,
    loaded: bool,
    head_text: Option<String>,
    is_untracked: bool,
    markers: DiffMarkers,
}

#[derive(Debug, Clone)]
struct GitDiffRequest {
    buffer_id: BufferId,
    path: PathBuf,
    generation: u64,
}

#[derive(Clone)]
enum SearchEventSink {
    Proxy(EventLoopProxy<LumenEvent>),
    #[cfg(test)]
    Channel(mpsc::Sender<LumenEvent>),
}

impl SearchEventSink {
    fn send(&self, event: LumenEvent) {
        match self {
            Self::Proxy(proxy) => {
                let _ = proxy.send_event(event);
            }
            #[cfg(test)]
            Self::Channel(tx) => {
                let _ = tx.send(event);
            }
        }
    }
}

fn spawn_project_search_worker(
    sink: SearchEventSink,
    latest_generation: Arc<AtomicU64>,
) -> mpsc::Sender<SearchRequest> {
    let (tx, rx) = mpsc::channel::<SearchRequest>();
    let _ = std::thread::Builder::new()
        .name("lumen-project-search".to_string())
        .spawn(move || {
            while let Ok(mut req) = rx.recv() {
                loop {
                    match rx.recv_timeout(SEARCH_DEBOUNCE_DURATION) {
                        Ok(newer) => {
                            req = newer;
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }

                if latest_generation.load(Ordering::Acquire) != req.generation {
                    continue;
                }

                let req_gen = req.generation;
                let cancel_gen = Arc::clone(&latest_generation);
                let batch_gen = Arc::clone(&latest_generation);
                let batch_sink = sink.clone();

                let result = run_project_search_with_progress(
                    &req.root,
                    &req.options,
                    || cancel_gen.load(Ordering::Acquire) != req_gen,
                    |batch, _done| {
                        if batch_gen.load(Ordering::Acquire) != req_gen || batch.is_empty() {
                            return;
                        }
                        batch_sink.send(LumenEvent::ProjectSearchProgress {
                            generation: req_gen,
                            groups: batch.to_vec(),
                            done: false,
                            truncated: false,
                            error: None,
                        });
                    },
                );

                if latest_generation.load(Ordering::Acquire) != req_gen {
                    continue;
                }

                match result {
                    Ok(report) => {
                        if !report.cancelled {
                            sink.send(LumenEvent::ProjectSearchProgress {
                                generation: req_gen,
                                groups: Vec::new(),
                                done: true,
                                truncated: report.truncated,
                                error: None,
                            });
                        }
                    }
                    Err(err) => {
                        sink.send(LumenEvent::ProjectSearchProgress {
                            generation: req_gen,
                            groups: Vec::new(),
                            done: true,
                            truncated: false,
                            error: Some(err),
                        });
                    }
                }
            }
        });
    tx
}

fn spawn_git_diff_worker(
    sink: SearchEventSink,
    latest_gen: Arc<Mutex<HashMap<BufferId, u64>>>,
) -> mpsc::Sender<GitDiffRequest> {
    let (tx, rx) = mpsc::channel::<GitDiffRequest>();
    let _ = std::thread::Builder::new()
        .name("lumen-git-diff".to_string())
        .spawn(move || {
            while let Ok(req) = rx.recv() {
                let is_current = latest_gen
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&req.buffer_id).copied())
                    == Some(req.generation);
                if !is_current {
                    continue;
                }

                let res = lumen_core::fetch_git_head_content(&req.path);

                let still_current = latest_gen
                    .lock()
                    .ok()
                    .and_then(|map| map.get(&req.buffer_id).copied())
                    == Some(req.generation);
                if !still_current {
                    continue;
                }

                let is_untracked = res.status == GitHeadStatus::Untracked;
                sink.send(LumenEvent::GitHeadLoaded {
                    buffer_id: req.buffer_id,
                    path: req.path,
                    generation: req.generation,
                    head_text: res.head_text,
                    is_untracked,
                });
            }
        });
    tx
}

#[derive(Debug, Clone)]
enum UiDebounceMsg {
    Hover {
        generation: u64,
        kind: LspServerKind,
        path: PathBuf,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col: usize,
        delay_ms: u64,
    },
    Completion {
        generation: u64,
        kind: LspServerKind,
        path: PathBuf,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col: usize,
        delay_ms: u64,
    },
    CancelHover,
    CancelCompletion,
}

fn spawn_ui_debounce_worker(sink: SearchEventSink) -> mpsc::Sender<UiDebounceMsg> {
    let (tx, rx) = mpsc::channel::<UiDebounceMsg>();
    let _ = std::thread::Builder::new()
        .name("lumen-ui-debounce".to_string())
        .spawn(move || {
            let mut pending_hover: Option<(Instant, LumenEvent)> = None;
            let mut pending_completion: Option<(Instant, LumenEvent)> = None;
            loop {
                let now = Instant::now();
                if pending_hover
                    .as_ref()
                    .is_some_and(|(deadline, _)| *deadline <= now)
                    && let Some((_, ev)) = pending_hover.take()
                {
                    sink.send(ev);
                }
                if pending_completion
                    .as_ref()
                    .is_some_and(|(deadline, _)| *deadline <= now)
                    && let Some((_, ev)) = pending_completion.take()
                {
                    sink.send(ev);
                }

                let next_deadline = match (&pending_hover, &pending_completion) {
                    (Some((a, _)), Some((b, _))) => Some((*a).min(*b)),
                    (Some((a, _)), None) => Some(*a),
                    (None, Some((b, _))) => Some(*b),
                    (None, None) => None,
                };

                let msg = match next_deadline {
                    None => match rx.recv() {
                        Ok(m) => m,
                        Err(_) => return,
                    },
                    Some(deadline) => {
                        let wait = deadline.saturating_duration_since(Instant::now());
                        if wait.is_zero() {
                            continue;
                        }
                        match rx.recv_timeout(wait) {
                            Ok(m) => m,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                };
                match msg {
                    UiDebounceMsg::Hover {
                        generation,
                        kind,
                        path,
                        buffer_id,
                        pane_id,
                        line,
                        col,
                        delay_ms,
                    } => {
                        pending_hover = Some((
                            Instant::now() + Duration::from_millis(delay_ms),
                            LumenEvent::HoverDwell {
                                generation,
                                kind,
                                path,
                                buffer_id,
                                pane_id,
                                line,
                                col,
                            },
                        ));
                    }
                    UiDebounceMsg::Completion {
                        generation,
                        kind,
                        path,
                        buffer_id,
                        pane_id,
                        line,
                        col,
                        delay_ms,
                    } => {
                        pending_completion = Some((
                            Instant::now() + Duration::from_millis(delay_ms),
                            LumenEvent::CompletionDwell {
                                generation,
                                kind,
                                path,
                                buffer_id,
                                pane_id,
                                line,
                                col,
                            },
                        ));
                    }
                    UiDebounceMsg::CancelHover => pending_hover = None,
                    UiDebounceMsg::CancelCompletion => pending_completion = None,
                }
            }
        });
    tx
}

#[derive(Debug, Clone)]
struct PendingCompletionRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
    pane_id: usize,
    origin: (usize, u32),
}

#[derive(Debug, Clone)]
struct PendingHoverRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
    pane_id: usize,
    line: usize,
    col: usize,
}

#[derive(Debug, Clone)]
struct PendingReferencesRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
}

#[derive(Debug, Clone)]
struct PendingPrepareRenameRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
    pane_id: usize,
    line: usize,
    col: usize,
}

#[derive(Debug, Clone)]
struct PendingRenameRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    new_name: String,
}

#[derive(Debug, Clone)]
struct PendingSymbolsRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
}

#[derive(Debug, Clone)]
struct PendingCodeActionsRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
    pane_id: usize,
}

#[derive(Debug, Clone)]
struct PendingResolveActionRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
}

#[derive(Debug, Clone)]
struct PendingExecuteCommandRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    title: String,
}

#[derive(Debug, Clone)]
struct PendingFormattingRequest {
    kind: LspServerKind,
    request_id: u64,
    generation: u64,
    buffer_id: BufferId,
    doc_revision: usize,
    save_after: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
enum LspEventAction {
    Ignored,
    Redraw,
    InitializedOpenCurrent,
    JumpToDefinition(lumen_lsp::LocationTarget),
    CompletionResult {
        request_id: u64,
        items: Vec<CompletionCandidate>,
        is_incomplete: bool,
    },
    HoverResult {
        request_id: u64,
        info: Option<HoverInfo>,
    },
    ReferencesResult {
        request_id: u64,
        locations: Vec<ReferenceLocation>,
        error: Option<String>,
    },
    PrepareRenameResult {
        request_id: u64,
        range: Option<RangeDto>,
        placeholder: Option<String>,
        error: Option<String>,
    },
    RenameResult {
        request_id: u64,
        edits_by_path: Vec<(PathBuf, Vec<Utf16TextEdit>)>,
        unsupported_ops: Vec<String>,
        error: Option<String>,
    },
    DocumentSymbolsResult {
        request_id: u64,
        symbols: Vec<OutlineSymbol>,
        error: Option<String>,
    },
    CodeActionsResult {
        request_id: u64,
        actions: Vec<CodeActionItem>,
        error: Option<String>,
    },
    CodeActionResolved {
        request_id: u64,
        action: Option<CodeActionItem>,
        error: Option<String>,
    },
    ExecuteCommandResult {
        request_id: u64,
        ok: bool,
        error: Option<String>,
    },
    FormatResult {
        request_id: u64,
        edits: Vec<Utf16TextEdit>,
        timed_out: bool,
        error: Option<String>,
    },
}

#[derive(Debug, Default)]
struct KindLspState {
    session_id: u64,
    status: LspStatus,
    diagnostic_store: DiagnosticStore,
    pending_definition_id: Option<u64>,
}

#[allow(dead_code)]
#[derive(Debug, Default)]
struct LspUiState {
    // Legacy single-session fields retained for direct state tests.
    session_id: u64,
    enabled: bool,
    status: LspStatus,
    diagnostic_store: DiagnosticStore,
    pending_definition_id: Option<u64>,
    per_kind: HashMap<LspServerKind, KindLspState>,
}

#[allow(dead_code)]
impl LspUiState {
    fn new() -> Self {
        Self::default()
    }

    fn kind_state_mut(&mut self, kind: LspServerKind) -> &mut KindLspState {
        self.per_kind.entry(kind).or_default()
    }

    fn begin_start_kind(&mut self, kind: LspServerKind) {
        let state = self.kind_state_mut(kind);
        state.session_id = state.session_id.wrapping_add(1);
        state.status = LspStatus::Starting;
        state.pending_definition_id = None;
        state.diagnostic_store.clear();
    }

    fn set_kind_session(&mut self, kind: LspServerKind, session_id: u64) {
        let state = self.kind_state_mut(kind);
        state.session_id = session_id;
        if !matches!(state.status, LspStatus::NotFound { .. }) {
            state.status = LspStatus::Starting;
        }
    }

    fn set_kind_status(&mut self, kind: LspServerKind, status: LspStatus) {
        self.kind_state_mut(kind).status = status;
    }

    fn status_for_kind(&self, kind: LspServerKind) -> LspStatus {
        self.per_kind
            .get(&kind)
            .map(|s| s.status.clone())
            .unwrap_or(LspStatus::Off)
    }

    fn shutdown_kind_reset(&mut self, kind: LspServerKind) {
        let state = self.kind_state_mut(kind);
        state.session_id = state.session_id.wrapping_add(1);
        state.status = LspStatus::Off;
        state.pending_definition_id = None;
        state.diagnostic_store.clear();
    }

    fn reset_all_kinds(&mut self) {
        for kind in LspServerKind::ALL {
            self.shutdown_kind_reset(kind);
        }
    }

    fn set_pending_definition_kind(&mut self, kind: LspServerKind, id: Option<u64>) {
        self.kind_state_mut(kind).pending_definition_id = id;
    }

    fn apply_kind_event(
        &mut self,
        kind: LspServerKind,
        event_session_id: u64,
        lsp_event: LspEvent,
    ) -> LspEventAction {
        let Some(state) = self.per_kind.get_mut(&kind) else {
            return LspEventAction::Ignored;
        };
        if event_session_id != state.session_id {
            return LspEventAction::Ignored;
        }
        match lsp_event {
            LspEvent::Initialized { .. } => {
                if !matches!(state.status, LspStatus::NotFound { .. }) {
                    state.status = LspStatus::Ready {
                        error_count: state.diagnostic_store.total_error_count(),
                    };
                }
                LspEventAction::Redraw
            }
            LspEvent::Diagnostics { path, diagnostics } => {
                state.diagnostic_store.replace_for_path(&path, diagnostics);
                if matches!(state.status, LspStatus::Ready { .. }) {
                    state.status = LspStatus::Ready {
                        error_count: state.diagnostic_store.total_error_count(),
                    };
                }
                LspEventAction::Redraw
            }
            LspEvent::DefinitionResult { request_id, target } => {
                if state.pending_definition_id != Some(request_id) {
                    return LspEventAction::Ignored;
                }
                state.pending_definition_id = None;
                match target {
                    Some(loc) => LspEventAction::JumpToDefinition(loc),
                    None => LspEventAction::Ignored,
                }
            }
            LspEvent::CompletionResult {
                request_id,
                items,
                is_incomplete,
            } => LspEventAction::CompletionResult {
                request_id,
                items,
                is_incomplete,
            },
            LspEvent::HoverResult { request_id, info } => {
                LspEventAction::HoverResult { request_id, info }
            }
            LspEvent::ReferencesResult {
                request_id,
                locations,
                error,
            } => LspEventAction::ReferencesResult {
                request_id,
                locations,
                error,
            },
            LspEvent::PrepareRenameResult {
                request_id,
                range,
                placeholder,
                error,
            } => LspEventAction::PrepareRenameResult {
                request_id,
                range,
                placeholder,
                error,
            },
            LspEvent::RenameResult {
                request_id,
                edits_by_path,
                unsupported_ops,
                error,
            } => LspEventAction::RenameResult {
                request_id,
                edits_by_path,
                unsupported_ops,
                error,
            },
            LspEvent::DocumentSymbolsResult {
                request_id,
                symbols,
                error,
            } => LspEventAction::DocumentSymbolsResult {
                request_id,
                symbols,
                error,
            },
            LspEvent::CodeActionsResult {
                request_id,
                actions,
                error,
            } => LspEventAction::CodeActionsResult {
                request_id,
                actions,
                error,
            },
            LspEvent::CodeActionResolved {
                request_id,
                action,
                error,
            } => LspEventAction::CodeActionResolved {
                request_id,
                action,
                error,
            },
            LspEvent::ExecuteCommandResult {
                request_id,
                ok,
                error,
            } => LspEventAction::ExecuteCommandResult {
                request_id,
                ok,
                error,
            },
            LspEvent::FormatResult {
                request_id,
                edits,
                timed_out,
                error,
            } => LspEventAction::FormatResult {
                request_id,
                edits,
                timed_out,
                error,
            },
            LspEvent::Error { message } => {
                eprintln!("lumen: LSP error: {message}");
                state.status = LspStatus::Error;
                LspEventAction::Redraw
            }
            LspEvent::Exited { .. } => {
                if !matches!(state.status, LspStatus::Off) {
                    state.status = LspStatus::Error;
                }
                LspEventAction::Redraw
            }
        }
    }

    fn diagnostics_for_path(&self, path: &Path) -> &[lumen_core::DiagnosticItem] {
        for state in self.per_kind.values() {
            let items = state.diagnostic_store.for_path(path);
            if !items.is_empty() {
                return items;
            }
        }
        self.diagnostic_store.for_path(path)
    }

    fn begin_start(&mut self) -> u64 {
        self.session_id = self.session_id.wrapping_add(1);
        self.enabled = true;
        self.status = LspStatus::Starting;
        self.pending_definition_id = None;
        self.session_id
    }

    fn fail_start(&mut self) {
        self.enabled = false;
        self.status = LspStatus::Error;
    }

    fn shutdown_reset(&mut self) {
        self.session_id = self.session_id.wrapping_add(1);
        self.enabled = false;
        self.status = LspStatus::Off;
        self.pending_definition_id = None;
        self.diagnostic_store.clear();
    }

    fn clear_path(&mut self, path: &Path) {
        self.diagnostic_store.clear_path(path);
        if matches!(self.status, LspStatus::Ready { .. }) {
            self.status = LspStatus::Ready {
                error_count: self.diagnostic_store.total_error_count(),
            };
        }
        for state in self.per_kind.values_mut() {
            state.diagnostic_store.clear_path(path);
            if matches!(state.status, LspStatus::Ready { .. }) {
                state.status = LspStatus::Ready {
                    error_count: state.diagnostic_store.total_error_count(),
                };
            }
        }
    }

    fn apply_event(&mut self, event_session_id: u64, lsp_event: LspEvent) -> LspEventAction {
        if !self.enabled || event_session_id != self.session_id {
            return LspEventAction::Ignored;
        }

        match lsp_event {
            LspEvent::Initialized { .. } => {
                self.status = LspStatus::Ready {
                    error_count: self.diagnostic_store.total_error_count(),
                };
                LspEventAction::InitializedOpenCurrent
            }
            LspEvent::Diagnostics { path, diagnostics } => {
                self.diagnostic_store.replace_for_path(&path, diagnostics);
                if matches!(self.status, LspStatus::Ready { .. }) {
                    self.status = LspStatus::Ready {
                        error_count: self.diagnostic_store.total_error_count(),
                    };
                }
                LspEventAction::Redraw
            }
            LspEvent::DefinitionResult { request_id, target } => {
                if self.pending_definition_id != Some(request_id) {
                    return LspEventAction::Ignored;
                }
                self.pending_definition_id = None;
                match target {
                    Some(loc) => LspEventAction::JumpToDefinition(loc),
                    None => LspEventAction::Ignored,
                }
            }
            LspEvent::CompletionResult { .. }
            | LspEvent::HoverResult { .. }
            | LspEvent::ReferencesResult { .. }
            | LspEvent::PrepareRenameResult { .. }
            | LspEvent::RenameResult { .. }
            | LspEvent::DocumentSymbolsResult { .. }
            | LspEvent::CodeActionsResult { .. }
            | LspEvent::CodeActionResolved { .. }
            | LspEvent::ExecuteCommandResult { .. }
            | LspEvent::FormatResult { .. } => LspEventAction::Ignored,
            LspEvent::Error { message } => {
                eprintln!("lumen: LSP error: {message}");
                self.status = LspStatus::Error;
                LspEventAction::Redraw
            }
            LspEvent::Exited { .. } => {
                self.status = LspStatus::Error;
                LspEventAction::Redraw
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StartupOptions {
    pub no_session: bool,
    pub extra_files: Vec<PathBuf>,
    pub explicit_file_launch: bool,
}

pub struct App {
    buffers: BufferManager,
    layout: WorkspaceLayoutState,
    active_scroll_y: f32,
    last_synced_editor_scroll: f32,
    editor_view: EditorView,
    highlighter: SyntaxHighlighter,
    workspace_index: WorkspaceIndex,
    file_tree: FileTree,
    sidebar_mode: SidebarMode,
    project_search: ProjectSearchPanelState,
    refs: ProjectSearchPanelState,
    search_tx: Option<mpsc::Sender<SearchRequest>>,
    search_generation: Arc<AtomicU64>,
    palette: PaletteState,
    search_overlay: SearchOverlayState,
    focus_target: FocusTarget,
    config: LumenConfig,
    config_load_had_error: bool,
    resolved_theme: ResolvedTheme,
    status_flash: Option<StatusFlash>,
    sidebar_resizing: bool,
    split_dragging: bool,
    last_divider_pos_px: Option<i32>,
    quit_requested: bool,
    #[cfg(test)]
    config_path_override: Option<PathBuf>,
    git_branch: Option<String>,
    cursor_pos_px: Option<(f64, f64)>,
    mouse_dragging: bool,
    last_click_time: Option<Instant>,
    last_click_char: Option<usize>,
    last_click_pane: Option<usize>,
    clipboard: Option<arboard::Clipboard>,
    lsp_manager: LspManager,
    lsp_ui: LspUiState,
    completion_popup: CompletionPopupState,
    hover_tooltip: HoverTooltipState,
    rename_popup: RenamePopupState,
    code_action_popup: CodeActionPopupState,
    completion_generation: Arc<AtomicU64>,
    hover_generation: Arc<AtomicU64>,
    references_generation: Arc<AtomicU64>,
    rename_generation: Arc<AtomicU64>,
    symbols_generation: Arc<AtomicU64>,
    code_actions_generation: Arc<AtomicU64>,
    code_action_resolve_generation: Arc<AtomicU64>,
    formatting_generation: Arc<AtomicU64>,
    ui_debounce_tx: Option<mpsc::Sender<UiDebounceMsg>>,
    active_completion_request: Option<PendingCompletionRequest>,
    active_hover_request: Option<PendingHoverRequest>,
    pending_references: Option<PendingReferencesRequest>,
    pending_prepare_rename: Option<PendingPrepareRenameRequest>,
    pending_rename: Option<PendingRenameRequest>,
    pending_symbols: Option<PendingSymbolsRequest>,
    pending_code_actions: Option<PendingCodeActionsRequest>,
    pending_resolve_action: Option<PendingResolveActionRequest>,
    pending_execute_command: Option<PendingExecuteCommandRequest>,
    pending_formatting: Option<PendingFormattingRequest>,
    goto_line_origin: Option<NavLocation>,
    palette_symbols_buffer: Option<BufferId>,
    nav_history: NavigationHistory,
    session_disabled: bool,
    event_sink: Option<SearchEventSink>,
    terminal_session: Option<TerminalSession>,
    terminal_visible: bool,
    terminal_resizing: bool,
    terminal_selecting: bool,
    terminal_selection: TerminalSelection,
    terminal_exit_code: Option<Option<u32>>,
    terminal_wakeup_pending: Arc<AtomicBool>,
    terminal_cell_w_logical: Option<f32>,
    git_diffs: HashMap<BufferId, BufferGitDiffState>,
    next_git_generation: u64,
    git_latest_gen: Arc<Mutex<HashMap<BufferId, u64>>>,
    git_tx: Option<mpsc::Sender<GitDiffRequest>>,
    modifiers: ModifiersState,
    renderer: Option<GpuRenderer>,
    recovery_redraws: u8,
}

impl Drop for App {
    fn drop(&mut self) {
        self.shutdown_terminal();
        self.shutdown_git_worker();
        self.shutdown_search_worker();
        self.ui_debounce_tx.take();
        self.lsp_manager.shutdown_all();
    }
}

impl App {
    #[allow(dead_code)]
    pub fn new(
        doc: Document,
        workspace_root: PathBuf,
        lsp_proxy: EventLoopProxy<LumenEvent>,
    ) -> Self {
        Self::new_with_options(doc, workspace_root, lsp_proxy, StartupOptions::default())
    }

    pub fn new_with_options(
        doc: Document,
        workspace_root: PathBuf,
        lsp_proxy: EventLoopProxy<LumenEvent>,
        options: StartupOptions,
    ) -> Self {
        let (mut config, warning) = lumen_core::load_config();
        config.sanitize();
        let config_load_had_error = warning.is_some();
        let buffers = BufferManager::from_document(doc);
        let initial_id = buffers.buffer_ids()[0];
        let layout = WorkspaceLayoutState::new(initial_id);
        let git_branch = detect_branch_for_doc_or_root(
            buffers.get(initial_id).and_then(Document::path),
            &workspace_root,
        );
        let file_tree = FileTree::new(&workspace_root);
        let resolved_theme = ResolvedTheme::from_config(&config.theme);
        let project_search =
            ProjectSearchPanelState::new(config.search.case_sensitive, config.search.use_regex);
        let refs = ProjectSearchPanelState::new(false, false);
        let search_generation = Arc::new(AtomicU64::new(0));
        let event_sink = SearchEventSink::Proxy(lsp_proxy.clone());
        let search_tx = Some(spawn_project_search_worker(
            event_sink.clone(),
            Arc::clone(&search_generation),
        ));
        let git_latest_gen = Arc::new(Mutex::new(HashMap::new()));
        let git_tx = Some(spawn_git_diff_worker(
            event_sink.clone(),
            Arc::clone(&git_latest_gen),
        ));
        let ui_debounce_tx = Some(spawn_ui_debounce_worker(event_sink.clone()));
        let mut lsp_manager = LspManager::with_config(config.lsp.clone());
        {
            let proxy = lsp_proxy.clone();
            lsp_manager.set_event_handler(move |kind, session_id, event| {
                let _ = proxy.send_event(LumenEvent::Lsp {
                    kind,
                    session_id,
                    event,
                });
            });
        }

        let mut app = Self {
            buffers,
            layout,
            active_scroll_y: 0.0,
            last_synced_editor_scroll: 0.0,
            editor_view: EditorView::default(),
            highlighter: SyntaxHighlighter::new(),
            workspace_index: WorkspaceIndex::new(workspace_root),
            file_tree,
            sidebar_mode: SidebarMode::Files,
            project_search,
            refs,
            search_tx,
            search_generation,
            palette: PaletteState::new(),
            search_overlay: SearchOverlayState::new(),
            focus_target: FocusTarget::Editor,
            config,
            config_load_had_error,
            resolved_theme,
            status_flash: None,
            sidebar_resizing: false,
            split_dragging: false,
            last_divider_pos_px: None,
            quit_requested: false,
            #[cfg(test)]
            config_path_override: None,
            git_branch,
            cursor_pos_px: None,
            mouse_dragging: false,
            last_click_time: None,
            last_click_char: None,
            last_click_pane: None,
            clipboard: arboard::Clipboard::new().ok(),
            lsp_manager,
            lsp_ui: LspUiState::new(),
            completion_popup: CompletionPopupState::new(),
            hover_tooltip: HoverTooltipState::new(),
            rename_popup: RenamePopupState::new(),
            code_action_popup: CodeActionPopupState::new(),
            completion_generation: Arc::new(AtomicU64::new(0)),
            hover_generation: Arc::new(AtomicU64::new(0)),
            references_generation: Arc::new(AtomicU64::new(0)),
            rename_generation: Arc::new(AtomicU64::new(0)),
            symbols_generation: Arc::new(AtomicU64::new(0)),
            code_actions_generation: Arc::new(AtomicU64::new(0)),
            code_action_resolve_generation: Arc::new(AtomicU64::new(0)),
            formatting_generation: Arc::new(AtomicU64::new(0)),
            ui_debounce_tx,
            active_completion_request: None,
            active_hover_request: None,
            pending_references: None,
            pending_prepare_rename: None,
            pending_rename: None,
            pending_symbols: None,
            pending_code_actions: None,
            pending_resolve_action: None,
            pending_execute_command: None,
            pending_formatting: None,
            goto_line_origin: None,
            palette_symbols_buffer: None,
            nav_history: NavigationHistory::new(),
            session_disabled: options.no_session,
            event_sink: Some(event_sink),
            terminal_session: None,
            terminal_visible: false,
            terminal_resizing: false,
            terminal_selecting: false,
            terminal_selection: TerminalSelection::new(),
            terminal_exit_code: None,
            terminal_wakeup_pending: Arc::new(AtomicBool::new(false)),
            terminal_cell_w_logical: None,
            git_diffs: HashMap::new(),
            next_git_generation: 0,
            git_latest_gen,
            git_tx,
            modifiers: ModifiersState::empty(),
            renderer: None,
            recovery_redraws: 0,
        };
        app.apply_config_to_view();
        app.request_git_head_for_buffer(initial_id);
        if let Some(w) = warning {
            app.set_status_flash(w, Duration::from_secs(6));
        }
        if !options.no_session
            && !options.explicit_file_launch
            && options.extra_files.is_empty()
            && app.config.session.restore_on_startup
        {
            app.restore_session();
        }
        for extra in &options.extra_files {
            app.open_document_path(extra, true);
        }
        app.auto_start_lsp_for_active_language();
        if app.config.terminal.auto_start {
            app.ensure_terminal_spawned();
        }
        app
    }

    fn shutdown_search_worker(&mut self) {
        self.search_generation.store(u64::MAX, Ordering::Release);
        drop(self.search_tx.take());
    }

    fn shutdown_git_worker(&mut self) {
        if let Ok(mut guard) = self.git_latest_gen.lock() {
            guard.clear();
        }
        drop(self.git_tx.take());
    }

    fn shutdown_terminal(&mut self) {
        if let Some(mut session) = self.terminal_session.take() {
            session.kill();
        }
    }

    fn current_terminal_grid_metrics(&self) -> TerminalGridMetrics {
        let metrics = self.current_layout_metrics();
        TerminalGridMetrics::compute(
            metrics.terminal_body_rect_px,
            self.config.terminal.font_size,
            self.config.terminal.line_height,
            self.terminal_cell_w_logical,
            metrics.scale_factor,
        )
    }

    fn sync_terminal_pty_size(&mut self) {
        if !self.terminal_visible {
            return;
        }
        let Some(ref session) = self.terminal_session else {
            return;
        };
        let grid = self.current_terminal_grid_metrics();
        if grid.body_rect_px[2] > 0.0 && grid.body_rect_px[3] > 0.0 {
            let _ = session.resize(grid.rows, grid.cols);
        }
    }

    fn ensure_terminal_spawned(&mut self) -> bool {
        if self.terminal_session.is_some() {
            return true;
        }

        let metrics = self.current_layout_metrics();
        let (rows, cols) = if metrics.terminal_visible
            && metrics.terminal_body_rect_px[2] > 0.0
            && metrics.terminal_body_rect_px[3] > 0.0
        {
            let grid = self.current_terminal_grid_metrics();
            (grid.rows, grid.cols)
        } else {
            (24, 80)
        };

        let wakeup_pending = Arc::clone(&self.terminal_wakeup_pending);
        let dirty_sink = self.event_sink.clone();
        let exit_sink = self.event_sink.clone();

        match TerminalSession::spawn(
            &self.config.terminal.shell,
            self.workspace_index.root(),
            rows,
            cols,
            self.config.terminal.scrollback_lines,
            move || {
                if wakeup_pending
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                    && let Some(ref s) = dirty_sink
                {
                    s.send(LumenEvent::TerminalOutput);
                }
            },
            move |exit_code| {
                if let Some(ref s) = exit_sink {
                    s.send(LumenEvent::TerminalExited { exit_code });
                }
            },
        ) {
            Ok(session) => {
                self.terminal_exit_code = None;
                self.terminal_session = Some(session);
                true
            }
            Err(err) => {
                self.set_status_flash(
                    format!("Terminal spawn failed: {err}"),
                    Duration::from_secs(5),
                );
                self.terminal_visible = false;
                self.editor_view
                    .set_terminal(false, self.config.terminal.height);
                self.clamp_all_pane_scrolls();
                self.focus_target = FocusTarget::Editor;
                false
            }
        }
    }

    fn toggle_terminal(&mut self) {
        if !self.terminal_visible {
            self.palette.close();
            self.search_overlay.close();
            self.terminal_visible = true;
            self.editor_view
                .set_terminal(true, self.config.terminal.height);
            self.clamp_all_pane_scrolls();
            if self.ensure_terminal_spawned() {
                self.focus_target = FocusTarget::Terminal;
                self.sync_terminal_pty_size();
                self.terminal_wakeup_pending.store(false, Ordering::Release);
            }
        } else {
            self.terminal_visible = false;
            self.terminal_selecting = false;
            self.terminal_resizing = false;
            self.editor_view
                .set_terminal(false, self.config.terminal.height);
            self.clamp_all_pane_scrolls();
            if self.focus_target == FocusTarget::Terminal {
                self.focus_target = FocusTarget::Editor;
            }
        }
    }

    fn request_git_head_for_buffer(&mut self, buffer_id: BufferId) {
        if !self.config.git.diff_markers {
            return;
        }
        let Some(doc) = self.buffers.get(buffer_id) else {
            return;
        };
        let Some(path) = doc.path().map(Path::to_path_buf) else {
            return;
        };
        self.next_git_generation = self.next_git_generation.wrapping_add(1).max(1);
        let generation = self.next_git_generation;
        let entry = self.git_diffs.entry(buffer_id).or_default();
        entry.generation = generation;
        if let Ok(mut guard) = self.git_latest_gen.lock() {
            guard.insert(buffer_id, generation);
        }
        if let Some(tx) = &self.git_tx {
            let _ = tx.send(GitDiffRequest {
                buffer_id,
                path,
                generation,
            });
        }
    }

    fn apply_git_head_loaded(
        &mut self,
        buffer_id: BufferId,
        path: PathBuf,
        generation: u64,
        head_text: Option<String>,
        is_untracked: bool,
    ) -> bool {
        let Some(doc) = self.buffers.get(buffer_id) else {
            return false;
        };
        if !doc
            .path()
            .is_some_and(|p| normalize_path(p) == normalize_path(&path))
        {
            return false;
        }
        let Some(state) = self.git_diffs.get_mut(&buffer_id) else {
            return false;
        };
        if state.generation != generation {
            return false;
        }
        state.loaded = true;
        state.head_text = head_text;
        state.is_untracked = is_untracked;
        state.markers = if self.config.git.diff_markers {
            compute_line_diff_guarded(
                state.head_text.as_deref(),
                &doc.text(),
                state.is_untracked,
            )
        } else {
            DiffMarkers::default()
        };
        true
    }

    fn recompute_git_diff_in_memory(&mut self, buffer_id: BufferId) {
        if !self.config.git.diff_markers {
            return;
        }
        let Some(doc) = self.buffers.get(buffer_id) else {
            return;
        };
        let Some(state) = self.git_diffs.get_mut(&buffer_id) else {
            return;
        };
        if !state.loaded {
            return;
        }
        state.markers = compute_line_diff_guarded(
            state.head_text.as_deref(),
            &doc.text(),
            state.is_untracked,
        );
    }

    fn remove_git_diff_state(&mut self, buffer_id: BufferId) {
        self.git_diffs.remove(&buffer_id);
        if let Ok(mut guard) = self.git_latest_gen.lock() {
            guard.remove(&buffer_id);
        }
    }

    fn active_doc(&self) -> &Document {
        self.buffers
            .get(self.layout.active_buffer_id())
            .expect("active buffer must exist")
    }

    fn active_doc_mut(&mut self) -> &mut Document {
        let id = self.layout.active_buffer_id();
        self.buffers.get_mut(id).expect("active buffer must exist")
    }

    fn current_layout_metrics(&self) -> LayoutMetrics {
        match &self.layout {
            WorkspaceLayoutState::Single(pane) => {
                let lines = self
                    .buffers
                    .get(pane.active_buffer_id())
                    .map_or(1, Document::len_lines);
                self.editor_view.metrics_for_panes(None, [lines, lines])
            }
            WorkspaceLayoutState::Split {
                axis,
                ratio,
                panes,
                active_pane,
            } => {
                let l0 = self
                    .buffers
                    .get(panes[0].active_buffer_id())
                    .map_or(1, Document::len_lines);
                let l1 = self
                    .buffers
                    .get(panes[1].active_buffer_id())
                    .map_or(1, Document::len_lines);
                self.editor_view
                    .metrics_for_panes(Some((*axis, *ratio, *active_pane)), [l0, l1])
            }
        }
    }

    fn active_pane_rect(&self) -> PaneRect {
        let metrics = self.current_layout_metrics();
        metrics.panes[metrics.active_pane_index.min(1)]
    }

    fn get_active_scroll_y(&self) -> f32 {
        if self.layout.is_split() {
            return self.active_scroll_y;
        }
        let ev_scroll = self.editor_view.scroll_y_logical();
        if (ev_scroll - self.last_synced_editor_scroll).abs() > 1e-4 {
            ev_scroll
        } else {
            self.active_scroll_y
        }
    }

    fn set_active_scroll_y(&mut self, scroll_y: f32) {
        let pane_rect = self.active_pane_rect();
        let total_lines = self.active_doc().len_lines();
        let clamped = self
            .editor_view
            .clamp_scroll_for_pane(scroll_y, &pane_rect, total_lines);
        self.active_scroll_y = clamped;
        self.editor_view.set_scroll_y_logical(clamped, total_lines);
        self.last_synced_editor_scroll = self.editor_view.scroll_y_logical();
    }

    fn clamp_all_pane_scrolls(&mut self) {
        let cur = self.get_active_scroll_y();
        self.clamp_all_pane_scrolls_with_active(cur);
    }

    fn clamp_all_pane_scrolls_with_active(&mut self, active_scroll: f32) {
        self.set_active_scroll_y(active_scroll);

        let metrics = self.current_layout_metrics();
        if let WorkspaceLayoutState::Split {
            panes, active_pane, ..
        } = &mut self.layout
        {
            let sibling_idx = 1 - (*active_pane).min(1);
            let sibling_rect = metrics.panes[sibling_idx];
            let sibling_h = self.editor_view.editor_height_logical_for_pane(&sibling_rect);
            let sibling_pane = &mut panes[sibling_idx];
            for (&buf_id, view_state) in sibling_pane.view_states.iter_mut() {
                let total_lines = self.buffers.get(buf_id).map_or(1, Document::len_lines);
                let max_scroll = self
                    .editor_view
                    .max_scroll_logical_for_height(sibling_h, total_lines);
                if !view_state.scroll_y.is_finite() || view_state.scroll_y < 0.0 {
                    view_state.scroll_y = 0.0;
                } else {
                    view_state.scroll_y = view_state.scroll_y.min(max_scroll);
                }
            }
        }
    }

    fn save_active_pane_view_state(&mut self) {
        let active_buf = self.layout.active_buffer_id();
        let scroll_y = self.get_active_scroll_y();
        if let Some(doc) = self.buffers.get(active_buf) {
            self.layout
                .active_pane_mut()
                .save_view_state(active_buf, doc, scroll_y);
        }
    }

    fn restore_active_pane_view_state(&mut self) {
        let active_buf = self.layout.active_buffer_id();
        let saved_scroll = {
            let Some(doc) = self.buffers.get_mut(active_buf) else {
                return;
            };
            self.layout
                .active_pane()
                .restore_view_state(active_buf, doc)
        };
        self.set_active_scroll_y(saved_scroll);
    }

    fn effective_config_path(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            self.config_path_override.clone()
        }
        #[cfg(not(test))]
        {
            lumen_core::config_path()
        }
    }

    fn set_status_flash(&mut self, msg: impl Into<String>, duration: Duration) {
        self.status_flash = Some(StatusFlash {
            message: msg.into(),
            expires_at: Instant::now() + duration,
            is_error: false,
        });
    }

    fn set_error_flash(&mut self, msg: impl Into<String>, duration: Duration) {
        self.status_flash = Some(StatusFlash {
            message: msg.into(),
            expires_at: Instant::now() + duration,
            is_error: true,
        });
    }

    fn expire_status_flash(&mut self) {
        if let Some(ref flash) = self.status_flash
            && Instant::now() >= flash.expires_at
        {
            self.status_flash = None;
        }
    }

    #[cfg(test)]
    fn active_status_flash(&mut self) -> Option<&str> {
        self.expire_status_flash();
        self.status_flash.as_ref().map(|f| f.message.as_str())
    }

    fn effective_focus(&self) -> FocusTarget {
        if self.palette.is_open() {
            FocusTarget::Palette
        } else if self.search_overlay.is_open() {
            FocusTarget::Search
        } else {
            self.focus_target
        }
    }

    fn sidebar_content_top_y_px(&self, metrics: &LayoutMetrics) -> f32 {
        SidebarModeSwitcherLayout::compute(metrics, self.sidebar_mode)
            .map_or(metrics.editor_top_y_px, |sw| sw.content_top_y_px())
    }

    fn sidebar_visible_rows(&self) -> usize {
        let metrics = self.current_layout_metrics();
        let content_top_y = self.sidebar_content_top_y_px(&metrics);
        SidebarLayout::max_visible_rows_below_y(&metrics, content_top_y)
    }

    fn project_search_visible_rows(&self) -> usize {
        let metrics = self.current_layout_metrics();
        let content_top_y = self.sidebar_content_top_y_px(&metrics);
        ProjectSearchLayout::max_visible_rows_below_y(&metrics, content_top_y)
    }

    fn clamp_file_tree_scroll(&mut self) {
        let vis = self.sidebar_visible_rows();
        self.file_tree.clamp_scroll(vis);
    }

    fn clamp_project_search_scroll(&mut self) {
        let vis = self.project_search_visible_rows();
        self.project_search.clamp_scroll(vis);
    }

    fn clamp_sidebar_scroll(&mut self) {
        match self.sidebar_mode {
            SidebarMode::Files => self.clamp_file_tree_scroll(),
            SidebarMode::Search => self.clamp_project_search_scroll(),
            SidebarMode::Refs => self.clamp_refs_scroll(),
        }
    }

    fn trigger_project_search(&mut self) {
        let generation = self.project_search.begin_search();
        self.search_generation.store(generation, Ordering::Release);
        if self.project_search.query().is_empty() {
            return;
        }
        if let Some(tx) = &self.search_tx {
            let options = SearchOptions {
                query: self.project_search.query().to_string(),
                case_sensitive: self.project_search.case_sensitive(),
                use_regex: self.project_search.use_regex(),
                max_total_matches: self.config.search.max_results,
                max_per_file: DEFAULT_MAX_PER_FILE,
            };
            let _ = tx.send(SearchRequest {
                generation,
                root: self.workspace_index.root().to_path_buf(),
                options,
            });
        }
    }

    fn apply_config_to_view(&mut self) {
        let saved_scroll = self.get_active_scroll_y();
        self.config.sanitize();
        let total_lines = self.active_doc().len_lines();
        self.editor_view.set_font_metrics(
            self.config.editor.font_size,
            self.config.editor.line_height,
            total_lines,
        );
        self.editor_view
            .set_show_line_numbers(self.config.editor.show_line_numbers);
        self.editor_view
            .set_sidebar(self.config.ui.sidebar_visible, self.config.ui.sidebar_width);
        self.editor_view
            .set_show_status_bar(self.config.ui.show_status_bar, total_lines);
        self.editor_view
            .set_terminal(self.terminal_visible, self.config.terminal.height);
        self.terminal_cell_w_logical = None;
        if !self.config.ui.sidebar_visible
            && matches!(
                self.focus_target,
                FocusTarget::SidebarFiles
                    | FocusTarget::ProjectSearchInput
                    | FocusTarget::ProjectSearchResults
            )
        {
            self.focus_target = FocusTarget::Editor;
        }
        self.resolved_theme = ResolvedTheme::from_config(&self.config.theme);
        self.clamp_sidebar_scroll();
        self.clamp_all_pane_scrolls_with_active(saved_scroll);
        self.sync_terminal_pty_size();
    }

    fn persist_config_if_safe(&mut self) {
        if self.config_load_had_error {
            return;
        }
        let Some(path) = self.effective_config_path() else {
            return;
        };
        if let Err(err) = lumen_core::save_config_to_path(&self.config, &path) {
            self.set_status_flash(format!("Config save failed: {err}"), Duration::from_secs(5));
        }
    }

    fn reload_and_apply_config(&mut self) {
        let (mut cfg, warning) = match self.effective_config_path() {
            Some(path) => lumen_core::load_config_from_path(&path),
            None => (LumenConfig::default(), None),
        };
        cfg.sanitize();
        self.config_load_had_error = warning.is_some();
        self.config = cfg;
        self.lsp_manager.set_config(self.config.lsp.clone());
        self.apply_config_to_view();
        if self.config.git.diff_markers {
            for buf_id in self.buffers.buffer_ids().to_vec() {
                let is_loaded = self.git_diffs.get(&buf_id).is_some_and(|s| s.loaded);
                if is_loaded {
                    self.recompute_git_diff_in_memory(buf_id);
                } else {
                    self.request_git_head_for_buffer(buf_id);
                }
            }
        }
        if !self.project_search.query().is_empty() {
            self.trigger_project_search();
        }
        if let Some(w) = warning {
            self.set_status_flash(w, Duration::from_secs(6));
        } else {
            self.set_status_flash("Config reloaded", Duration::from_secs(3));
        }
    }

    fn request_redraw(&self) {
        if let Some(renderer) = &self.renderer {
            renderer.window().request_redraw();
        }
    }

    fn update_window_title(&self) {
        if let Some(renderer) = &self.renderer {
            let doc = self.active_doc();
            let dirty_marker = if doc.is_dirty() { " *" } else { "" };
            let title = format!("Lumen — {}{}", doc.file_name(), dirty_marker);
            renderer.window().set_title(&title);
        }
    }

    fn refresh_git_branch(&mut self) {
        self.git_branch =
            detect_branch_for_doc_or_root(self.active_doc().path(), self.workspace_index.root());
    }

    fn after_tab_changed(&mut self) {
        self.dismiss_lsp_popups();
        if self.search_overlay.is_open() {
            let active_buf = self.layout.active_buffer_id();
            if let Some(doc) = self.buffers.get(active_buf) {
                self.search_overlay.refresh(doc);
            }
        }
        self.refresh_git_branch();
        self.update_window_title();
    }

    fn switch_to_tab(&mut self, index: usize) -> bool {
        let active_pane = self.layout.active_pane();
        if index == active_pane.active_tab || index >= active_pane.tabs.len() {
            return false;
        }
        self.save_active_pane_view_state();
        if !self.layout.active_pane_mut().switch_to(index) {
            return false;
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
        true
    }

    fn new_untitled_tab(&mut self) {
        self.save_active_pane_view_state();
        let new_id = self.buffers.new_untitled();
        self.layout.active_pane_mut().open_or_focus_tab(new_id);
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn next_tab(&mut self) {
        self.save_active_pane_view_state();
        self.layout.active_pane_mut().next_tab();
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn prev_tab(&mut self) {
        self.save_active_pane_view_state();
        self.layout.active_pane_mut().prev_tab();
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn close_active_tab(&mut self) {
        let outcome = self.layout.close_tab_in_active_pane(&mut self.buffers);
        if !outcome.still_open_elsewhere {
            self.remove_git_diff_state(outcome.closed_buffer_id);
            if let Some(closed_doc) = outcome.closed_doc
                && let Some(closed_path) = closed_doc.path()
            {
                self.lsp_ui.clear_path(closed_path);
                self.lsp_manager.route_did_close(closed_path);
            }
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn split_pane(&mut self, axis: SplitAxis) {
        self.save_active_pane_view_state();
        self.layout.split(axis);
        self.restore_active_pane_view_state();
        self.after_tab_changed();
        self.focus_target = FocusTarget::Editor;
    }

    fn focus_pane(&mut self, idx: usize) -> bool {
        if !self.layout.is_split() || idx >= 2 {
            return false;
        }
        if idx == self.layout.active_pane_index() {
            return false;
        }
        self.save_active_pane_view_state();
        if !self.layout.focus_pane(idx) {
            return false;
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
        self.focus_target = FocusTarget::Editor;
        true
    }

    fn focus_other_pane(&mut self) -> bool {
        if !self.layout.is_split() {
            return false;
        }
        let other = 1 - self.layout.active_pane_index().min(1);
        self.focus_pane(other)
    }

    fn close_active_pane(&mut self) -> bool {
        if !self.layout.is_split() {
            return false;
        }
        self.save_active_pane_view_state();
        let unreferenced_clean = self.layout.close_active_pane(&self.buffers);
        for buf_id in unreferenced_clean {
            self.remove_git_diff_state(buf_id);
            if let Some(doc) = self.buffers.close_buffer(buf_id)
                && let Some(closed_path) = doc.path()
            {
                self.lsp_ui.clear_path(closed_path);
                self.lsp_manager.route_did_close(closed_path);
            }
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
        self.focus_target = FocusTarget::Editor;
        true
    }

    fn switch_split_orientation(&mut self) -> bool {
        if !self.layout.switch_orientation() {
            return false;
        }
        self.clamp_all_pane_scrolls();
        true
    }

    fn jump_to_match(&mut self, m: MatchSpan) {
        let total_lines = {
            let doc = self.active_doc_mut();
            doc.set_cursor_line_col(m.line, m.col_start);
            doc.len_lines()
        };
        let pane_rect = self.active_pane_rect();
        let centered = self
            .editor_view
            .center_on_line_in_pane(&pane_rect, m.line, total_lines);
        self.set_active_scroll_y(centered);
        self.update_window_title();
    }

    fn jump_to_project_hit(&mut self, path: &Path, line: usize, col_start: usize, col_end: usize) {
        self.record_nav_origin();
        if self.open_document_path(path, false) {
            let total_lines = {
                let doc = self.active_doc_mut();
                doc.set_cursor_line_col(line, col_start);
                if col_end > col_start {
                    let clamped_line = line.min(doc.len_lines().saturating_sub(1));
                    let line_start = doc.rope().line_to_char(clamped_line);
                    let line_len = doc.line_len_chars(clamped_line);
                    let clamped_end = col_end.min(line_len);
                    doc.set_cursor_char(line_start + clamped_end, true);
                }
                doc.len_lines()
            };
            let pane_rect = self.active_pane_rect();
            let centered = self
                .editor_view
                .center_on_line_in_pane(&pane_rect, line, total_lines);
            self.set_active_scroll_y(centered);
            self.focus_target = FocusTarget::Editor;
            self.update_window_title();
        }
    }

    fn update_palette_rows_limit(&mut self) {
        let (_, h) = self.editor_view.viewport_size_px();
        let scale = self.editor_view.scale_factor_f32();
        self.palette
            .set_visible_rows_limit(PaletteState::max_visible_rows(h as f32, scale));
    }

    fn handle_tab_bar_click(&mut self, x_px: f64, y_px: f64) -> bool {
        if self.palette.is_open() {
            return false;
        }
        let metrics = self.current_layout_metrics();
        for pane_idx in 0..metrics.pane_count.min(2) {
            let Some(pane) = self.layout.pane(pane_idx) else {
                continue;
            };
            let tabs = self.buffers.tab_infos_for(&pane.tabs, pane.active_tab);
            let layout = TabBarLayout::compute_in_rect(
                &tabs,
                metrics.panes[pane_idx].tab_bar,
                metrics.scale_factor,
            );
            if let Some(tab_idx) = layout.hit_test(x_px as f32, y_px as f32) {
                let prev_focus = self.focus_target;
                self.focus_target = FocusTarget::Editor;
                if pane_idx != self.layout.active_pane_index() {
                    self.save_active_pane_view_state();
                    self.layout.focus_pane(pane_idx);
                    self.layout.active_pane_mut().switch_to(tab_idx);
                    self.restore_active_pane_view_state();
                    self.after_tab_changed();
                    return true;
                }
                return self.switch_to_tab(tab_idx) || prev_focus != self.focus_target;
            }
        }
        false
    }

    fn active_lsp_kind(&self) -> Option<LspServerKind> {
        server_kind_for_language(self.active_doc().language())
    }

    fn active_lsp_status(&self) -> LspStatus {
        let Some(kind) = self.active_lsp_kind() else {
            return LspStatus::Off;
        };
        let ui_status = self.lsp_ui.status_for_kind(kind);
        if matches!(ui_status, LspStatus::Off) {
            self.lsp_manager.status(kind)
        } else {
            ui_status
        }
    }

    fn collect_open_docs_for_kind(&self, kind: LspServerKind) -> Vec<OpenDocument> {
        let mut seen = HashSet::new();
        let mut docs = Vec::new();
        for (_, doc) in self.buffers.iter() {
            let Some(path) = doc.path() else {
                continue;
            };
            if server_kind_for_path(path) != Some(kind) {
                continue;
            }
            if !seen.insert(normalize_path(path)) {
                continue;
            }
            docs.push(OpenDocument::new(
                path.to_path_buf(),
                language_id_for_path(path),
                doc.text(),
            ));
        }
        docs
    }

    fn start_lsp_for_kind(&mut self, kind: LspServerKind) {
        let root = self.workspace_index.root().to_path_buf();
        if !root.exists() {
            return;
        }
        let open_docs = self.collect_open_docs_for_kind(kind);
        self.lsp_ui.begin_start_kind(kind);
        match self.lsp_manager.toggle_for(kind, &root, &open_docs) {
            Ok(true) => {
                let sid = self.lsp_manager.session_id(kind);
                self.lsp_ui.set_kind_session(kind, sid);
            }
            Ok(false) => {
                self.lsp_ui.set_kind_status(kind, LspStatus::Off);
            }
            Err(err) => {
                let status = self.lsp_manager.status(kind);
                if let LspStatus::NotFound { binary } = &status {
                    self.set_status_flash(
                        format!("LSP: {binary} not found in PATH"),
                        Duration::from_secs(6),
                    );
                } else {
                    self.set_status_flash(
                        format!("LSP failed: {err}"),
                        Duration::from_secs(5),
                    );
                }
                eprintln!("lumen: failed to start LSP: {err}");
                self.lsp_ui.set_kind_status(kind, status);
            }
        }
        self.request_redraw();
    }

    fn auto_start_lsp_for_active_language(&mut self) {
        let Some(kind) = self.active_lsp_kind() else {
            return;
        };
        let resolved = resolve_lsp_server_config(&self.config.lsp, kind);
        if resolved.enabled && resolved.auto_start && !self.lsp_manager.has_client(kind) {
            self.start_lsp_for_kind(kind);
        }
    }

    fn toggle_lsp(&mut self) {
        let Some(kind) = self.active_lsp_kind() else {
            self.set_status_flash("No language server for this file", Duration::from_secs(3));
            return;
        };
        if self.lsp_manager.is_running(kind) {
            let root = self.workspace_index.root().to_path_buf();
            self.dismiss_lsp_popups();
            self.lsp_ui.shutdown_kind_reset(kind);
            if let Err(err) = self.lsp_manager.toggle_for(kind, &root, &[]) {
                eprintln!("lumen: LSP shutdown error: {err}");
            }
        } else {
            self.start_lsp_for_kind(kind);
        }
    }

    fn restart_lsp(&mut self) {
        let Some(kind) = self.active_lsp_kind() else {
            return;
        };
        self.dismiss_lsp_popups();
        self.lsp_manager.shutdown_kind(kind);
        self.lsp_ui.shutdown_kind_reset(kind);
        self.start_lsp_for_kind(kind);
    }

    fn stop_all_lsp(&mut self) {
        self.dismiss_lsp_popups();
        self.lsp_manager.shutdown_all();
        self.lsp_ui.reset_all_kinds();
        self.set_status_flash("Stopped all language servers", Duration::from_secs(3));
        self.request_redraw();
    }

    fn shutdown_lsp(&mut self) {
        self.dismiss_lsp_popups();
        self.lsp_manager.shutdown_all();
        self.lsp_ui.reset_all_kinds();
    }

    fn dismiss_completion_popup(&mut self) {
        if let Some(old) = self.active_completion_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        self.completion_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(tx) = &self.ui_debounce_tx {
            let _ = tx.send(UiDebounceMsg::CancelCompletion);
        }
        self.completion_popup.close();
    }

    fn dismiss_hover_tooltip(&mut self) {
        if let Some(old) = self.active_hover_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        self.hover_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(tx) = &self.ui_debounce_tx {
            let _ = tx.send(UiDebounceMsg::CancelHover);
        }
        self.hover_tooltip.close();
    }

    fn dismiss_lsp_popups(&mut self) {
        self.dismiss_completion_popup();
        self.dismiss_hover_tooltip();
        self.code_action_popup.close();
        if self.pending_code_actions.is_some()
            || self.pending_resolve_action.is_some()
            || self.pending_execute_command.is_some()
        {
            self.cancel_pending_code_actions();
            self.code_actions_generation.fetch_add(1, Ordering::AcqRel);
            self.code_action_resolve_generation.fetch_add(1, Ordering::AcqRel);
        }
        if self.rename_popup.is_visible() || self.pending_prepare_rename.is_some() || self.pending_rename.is_some() {
            self.cancel_pending_rename_requests();
            self.rename_generation.fetch_add(1, Ordering::AcqRel);
            self.rename_popup.close();
        }
        if self.pending_symbols.is_some() {
            self.cancel_pending_symbols();
            self.symbols_generation.fetch_add(1, Ordering::AcqRel);
        }
        if self.pending_references.is_some() {
            self.cancel_pending_references();
            self.references_generation.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn select_next_occurrence_action(&mut self) {
        self.dismiss_completion_popup();
        self.dismiss_hover_tooltip();
        self.code_action_popup.close();
        let changed = self.active_doc_mut().select_next_occurrence();
        if changed {
            self.sync_after_editor_change(false);
            self.request_redraw();
        } else {
            self.set_status_flash("No more occurrences", Duration::from_secs(2));
            self.request_redraw();
        }
    }

    fn select_all_occurrences_action(&mut self) {
        self.dismiss_lsp_popups();
        let count = self.active_doc_mut().select_all_occurrences(200);
        if count > 1 {
            self.sync_after_editor_change(false);
            let msg = if count >= 200 {
                "Selected 200 occurrences (capped)".to_string()
            } else {
                format!("Selected {count} occurrences")
            };
            self.set_status_flash(msg, Duration::from_secs(3));
            self.request_redraw();
        } else {
            self.set_status_flash("No additional occurrences", Duration::from_secs(2));
            self.request_redraw();
        }
    }

    fn add_cursor_vertical_action(&mut self, delta_lines: isize) {
        self.dismiss_lsp_popups();
        self.active_doc_mut().add_cursor_vertical(delta_lines);
        self.sync_after_editor_change(false);
        self.request_redraw();
    }

    fn add_cursor_at_action(&mut self, char_idx: usize) {
        self.dismiss_lsp_popups();
        self.active_doc_mut().add_cursor_at(char_idx);
        self.sync_after_editor_change(false);
        self.request_redraw();
    }

    fn collapse_cursors_action(&mut self) -> bool {
        if self.active_doc().selections().len() <= 1 {
            return false;
        }
        self.active_doc_mut().collapse_to_primary_cursor();
        self.sync_after_editor_change(false);
        self.request_redraw();
        true
    }

    fn lsp_ready_for_kind(&self, kind: LspServerKind) -> bool {
        matches!(self.lsp_manager.status(kind), LspStatus::Ready { .. })
            || matches!(self.lsp_ui.status_for_kind(kind), LspStatus::Ready { .. })
    }

    fn active_buffer_lsp_context(
        &self,
    ) -> Option<(BufferId, usize, LspServerKind, PathBuf)> {
        let buf_id = self.layout.active_buffer_id();
        let doc = self.buffers.get(buf_id)?;
        let path = doc.path()?.to_path_buf();
        let kind = server_kind_for_path(&path)?;
        Some((buf_id, self.layout.active_pane_index(), kind, path))
    }

    fn identifier_prefix_at_cursor(doc: &Document) -> String {
        let (line, col) = doc.line_col();
        let line_str = doc.line_str(line).unwrap_or_default();
        let chars: Vec<char> = line_str.chars().take(col).collect();
        let mut start = chars.len();
        while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
            start -= 1;
        }
        chars[start..].iter().collect()
    }

    fn active_identifier_prefix(&self) -> String {
        Self::identifier_prefix_at_cursor(self.active_doc())
    }

    fn is_trigger_char(&self, kind: LspServerKind, c: char) -> bool {
        self.lsp_manager
            .trigger_chars_for(kind)
            .iter()
            .any(|t| t.chars().count() == 1 && t.chars().next() == Some(c))
    }

    fn request_completion_scheduled(&mut self, delay_ms: Option<u64>) -> bool {
        let Some((buffer_id, pane_id, kind, path)) = self.active_buffer_lsp_context() else {
            return false;
        };
        if !self.lsp_ready_for_kind(kind) {
            if delay_ms.is_none() {
                self.set_status_flash("LSP not ready", Duration::from_secs(2));
            }
            return false;
        }
        let doc = self.buffers.get(buffer_id).expect("active buffer exists");
        let (line, col_chars) = doc.line_col();
        let line_str = doc.line_str(line).unwrap_or_default();
        let origin = (line, char_col_to_utf16(&line_str, col_chars));
        let generation = self.completion_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(old) = self.active_completion_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        if delay_ms.is_none() {
            if let Some(tx) = &self.ui_debounce_tx {
                let _ = tx.send(UiDebounceMsg::CancelCompletion);
            }
            self.completion_popup.close();
        }
        if let Some(delay) = delay_ms
            && let Some(tx) = &self.ui_debounce_tx
        {
            let _ = tx.send(UiDebounceMsg::Completion {
                generation,
                kind,
                path,
                buffer_id,
                pane_id,
                line,
                col: col_chars,
                delay_ms: delay,
            });
            return true;
        }
        self.request_completion_now(
            generation,
            kind,
            path,
            buffer_id,
            pane_id,
            line,
            col_chars,
            origin,
        );
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn request_completion_now(
        &mut self,
        generation: u64,
        kind: LspServerKind,
        path: PathBuf,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col_chars: usize,
        origin: (usize, u32),
    ) {
        if generation != self.completion_generation.load(Ordering::Acquire) {
            return;
        }
        if let Some(old) = self.active_completion_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        if let Some(request_id) = self.lsp_manager.route_completion(&path, line, col_chars) {
            self.active_completion_request = Some(PendingCompletionRequest {
                kind,
                request_id,
                generation,
                buffer_id,
                pane_id,
                origin,
            });
        }
    }

    fn trigger_completion_manual(&mut self) {
        self.dismiss_hover_tooltip();
        self.request_completion_scheduled(None);
    }

    fn apply_completion_result(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        origin: (usize, u32),
        items: Vec<CompletionCandidate>,
        is_incomplete: bool,
    ) {
        if generation != self.completion_generation.load(Ordering::Acquire) {
            return;
        }
        if !self.buffers.contains(buffer_id)
            || self.layout.active_buffer_id() != buffer_id
        {
            return;
        }
        self.dismiss_hover_tooltip();
        if items.is_empty() {
            self.completion_popup.close();
            self.request_redraw();
            return;
        }
        let query = self.active_identifier_prefix();
        self.completion_popup.open(
            generation,
            buffer_id,
            pane_id,
            origin,
            items,
            is_incomplete,
            &query,
        );
        self.request_redraw();
    }

    fn accept_completion_item(&mut self, item: CompletionCandidate) {
        let Some(buf_id) = self.completion_popup.buffer_id else {
            return;
        };
        if buf_id != self.layout.active_buffer_id() {
            self.dismiss_completion_popup();
            return;
        }
        self.dismiss_completion_popup();
        let (insert_text, snippet_offset) = if item.is_snippet {
            strip_lsp_snippet(&item.insert_text)
        } else {
            (item.insert_text.clone(), None)
        };
        let (meta, cursor_target) = {
            let doc = self.active_doc_mut();
            let meta = if let Some(range) = item.text_edit_range {
                doc.apply_text_edit_range(
                    range.start_line,
                    range.start_character,
                    range.end_line,
                    range.end_character,
                    &insert_text,
                )
            } else {
                let (line, col) = doc.line_col();
                let line_str = doc.line_str(line).unwrap_or_default();
                let chars: Vec<char> = line_str.chars().collect();
                let mut start_col = col.min(chars.len());
                while start_col > 0
                    && (chars[start_col - 1].is_alphanumeric() || chars[start_col - 1] == '_')
                {
                    start_col -= 1;
                }
                if insert_text.starts_with('$')
                    && start_col > 0
                    && chars.get(start_col - 1) == Some(&'$')
                {
                    start_col -= 1;
                }
                let start_utf16 = char_col_to_utf16(&line_str, start_col);
                let end_utf16 = char_col_to_utf16(&line_str, col);
                doc.apply_text_edit_range(line, start_utf16, line, end_utf16, &insert_text)
            };
            let offset = snippet_offset.unwrap_or(meta.inserted_chars);
            let target = (meta.start_char + offset).min(doc.len_chars());
            doc.set_cursor_char(target, false);
            (meta, target)
        };
        let _ = (meta, cursor_target);
        self.sync_after_editor_change(true);
        self.update_window_title();
        self.request_redraw();
    }

    fn pane_scroll_y_for(&self, pane_idx: usize) -> f32 {
        let metrics = self.current_layout_metrics();
        if pane_idx >= metrics.pane_count.min(2) {
            return 0.0;
        }
        if pane_idx == self.layout.active_pane_index() {
            return self.get_active_scroll_y();
        }
        let Some(pane) = self.layout.pane(pane_idx) else {
            return 0.0;
        };
        let buf_id = pane.active_buffer_id();
        let total_lines = self.buffers.get(buf_id).map_or(1, Document::len_lines);
        let vs = pane.view_states.get(&buf_id).cloned().unwrap_or_default();
        self.editor_view
            .clamp_scroll_for_pane(vs.scroll_y, &metrics.panes[pane_idx], total_lines)
    }

    fn caret_rect_px_for_pane(
        &self,
        pane_idx: usize,
        line: usize,
        col_chars: usize,
    ) -> Option<[f32; 4]> {
        let metrics = self.current_layout_metrics();
        if pane_idx >= metrics.pane_count.min(2) {
            return None;
        }
        let pane = metrics.panes[pane_idx];
        let scroll = self.pane_scroll_y_for(pane_idx);
        let cell_w = self.editor_view.mono_cell_width_logical();
        let advance = col_chars as f32 * cell_w;
        self.editor_view
            .caret_rect_px_in_pane(scroll, &pane, line, advance, cell_w)
    }

    fn completion_popup_layout_for(&self) -> Option<CompletionPopupLayout> {
        if !self.completion_popup.visible {
            return None;
        }
        let metrics = self.current_layout_metrics();
        let pane_idx = self
            .completion_popup
            .pane_id
            .min(1)
            .min(metrics.pane_count.saturating_sub(1));
        let pane = metrics.panes[pane_idx];
        let doc = self.buffers.get(self.completion_popup.buffer_id?)?;
        let (line, col) = doc.line_col();
        let anchor = self
            .caret_rect_px_for_pane(pane_idx, line, col)
            .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 2.0, 18.0]);
        Some(
            self.completion_popup
                .layout(anchor, pane.editor, metrics.scale_factor),
        )
    }

    fn hover_tooltip_layout_for(&self) -> Option<HoverTooltipLayout> {
        if !self.hover_tooltip.visible {
            return None;
        }
        let metrics = self.current_layout_metrics();
        let pane_idx = self
            .hover_tooltip
            .pane_id
            .min(1)
            .min(metrics.pane_count.saturating_sub(1));
        let pane = metrics.panes[pane_idx];
        let (line, col) = self.hover_tooltip.anchor;
        let anchor = self
            .caret_rect_px_for_pane(pane_idx, line, col)
            .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 32.0, 18.0]);
        Some(
            self.hover_tooltip
                .layout(anchor, pane.editor, metrics.scale_factor),
        )
    }

    fn trigger_hover_manual(&mut self) {
        let Some((buffer_id, pane_idx, kind, path)) = self.active_buffer_lsp_context() else {
            return;
        };
        let (line, col) = {
            let doc = self.active_doc();
            doc.line_col()
        };
        let generation = self.hover_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(tx) = &self.ui_debounce_tx {
            let _ = tx.send(UiDebounceMsg::CancelHover);
        }
        if let Some(old) = self.active_hover_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        self.hover_tooltip.close();
        if self.lsp_ready_for_kind(kind) {
            self.request_hover_now(
                generation,
                kind,
                path,
                buffer_id,
                pane_idx,
                line,
                col,
            );
        } else if let Some(header) = self.diagnostic_header_at(buffer_id, line, col) {
            self.hover_tooltip.open(
                generation,
                buffer_id,
                pane_idx,
                (line, col),
                Vec::new(),
                Some(header),
            );
            self.request_redraw();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn request_hover_now(
        &mut self,
        generation: u64,
        kind: LspServerKind,
        path: PathBuf,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col: usize,
    ) {
        if generation != self.hover_generation.load(Ordering::Acquire) {
            return;
        }
        if let Some(old) = self.active_hover_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        if let Some(request_id) = self.lsp_manager.route_hover(&path, line, col) {
            self.active_hover_request = Some(PendingHoverRequest {
                kind,
                request_id,
                generation,
                buffer_id,
                pane_id,
                line,
                col,
            });
        }
    }

    fn diagnostic_header_at(
        &self,
        buffer_id: BufferId,
        line: usize,
        col: usize,
    ) -> Option<HoverDiagnosticHeader> {
        let doc = self.buffers.get(buffer_id)?;
        let path = doc.path()?;
        let items = self.lsp_ui.diagnostics_for_path(path);
        let mut best: Option<&lumen_core::DiagnosticItem> = None;
        for item in items {
            if item.line != line {
                continue;
            }
            let end = item.col_end;
            let covers = if end == usize::MAX {
                col >= item.col_start
            } else {
                col >= item.col_start && col < end.max(item.col_start + 1)
            };
            if covers {
                if best.is_none_or(|b| item.severity < b.severity) {
                    best = Some(item);
                }
            }
        }
        if best.is_none() {
            best = items
                .iter()
                .filter(|d| d.line == line)
                .min_by_key(|d| d.severity);
        }
        best.map(|item| HoverDiagnosticHeader {
            severity: item.severity,
            message: item.message.clone(),
        })
    }

    fn apply_hover_result(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col: usize,
        info: Option<HoverInfo>,
    ) {
        if generation != self.hover_generation.load(Ordering::Acquire) {
            return;
        }
        if !self.buffers.contains(buffer_id) {
            return;
        }
        let header = self.diagnostic_header_at(buffer_id, line, col);
        let blocks = info
            .map(|i| i.raw_markdown)
            .filter(|md| !md.trim().is_empty())
            .map(|md| parse_hover_markdown(&md))
            .unwrap_or_default();
        if blocks.is_empty() && header.is_none() {
            self.hover_tooltip.close();
            self.request_redraw();
            return;
        }
        self.hover_tooltip
            .open(generation, buffer_id, pane_id, (line, col), blocks, header);
        self.request_redraw();
    }

    fn hover_target_at_cursor(
        &self,
        x: f64,
        y: f64,
    ) -> Option<(BufferId, usize, LspServerKind, PathBuf, usize, usize)> {
        if self.palette.is_open()
            || self.search_overlay.is_open()
            || self.completion_popup.is_visible()
        {
            return None;
        }
        let metrics = self.current_layout_metrics();
        if metrics.contains_sidebar(x as f32, y as f32) {
            return None;
        }
        if self.terminal_visible && metrics.contains_terminal(x as f32, y as f32) {
            return None;
        }
        let pane_idx = metrics.pane_at(x as f32, y as f32)?;
        if !metrics.pane_editor_contains(pane_idx, x as f32, y as f32) {
            return None;
        }
        let pane = self.layout.pane(pane_idx)?;
        let buf_id = pane.active_buffer_id();
        let doc = self.buffers.get(buf_id)?;
        let path = doc.path()?;
        let kind = server_kind_for_path(path)?;
        let pane_rect = metrics.panes[pane_idx];
        let scroll = self.pane_scroll_y_for(pane_idx);
        let (line, col) = self.editor_view.pixel_to_line_col_in_pane(
            &pane_rect,
            scroll,
            doc,
            x,
            y,
        );
        let line_len = doc.line_len_chars(line);
        let scale = self.editor_view.scale_factor_f32().max(0.1);
        let cell_w = self.editor_view.mono_cell_width_logical();
        let rel_x_logical = ((x as f32 - pane_rect.text_origin_x_px) / scale).max(0.0);
        let raw_col = rel_x_logical / cell_w;
        if line_len == 0 || raw_col > line_len as f32 + 0.25 {
            return None;
        }
        let rel_y = (y as f32 - pane_rect.editor_top_y_px) / scale + scroll - TOP_PAD_LOGICAL;
        if rel_y < 0.0 {
            return None;
        }
        let max_content_y = doc.len_lines() as f32 * self.editor_view.line_height_logical();
        if rel_y > max_content_y {
            return None;
        }
        Some((
            buf_id,
            pane_idx,
            kind,
            path.to_path_buf(),
            line,
            col.min(line_len),
        ))
    }

    fn update_hover_target_for_cursor(&mut self, x: f64, y: f64) -> bool {
        let mut changed = false;
        if self.completion_popup.is_visible() {
            if let Some(tx) = &self.ui_debounce_tx {
                let _ = tx.send(UiDebounceMsg::CancelHover);
            }
            if self.hover_tooltip.visible {
                self.dismiss_hover_tooltip();
                changed = true;
            }
            return changed;
        }
        if self.hover_tooltip.visible {
            if let Some(layout) = self.hover_tooltip_layout_for()
                && self.hover_tooltip.contains_px(&layout, x as f32, y as f32)
            {
                if let Some(tx) = &self.ui_debounce_tx {
                    let _ = tx.send(UiDebounceMsg::CancelHover);
                }
                return false;
            }
            self.dismiss_hover_tooltip();
            changed = true;
        }
        if !self.config.lsp.hover_on_mouse {
            if let Some(tx) = &self.ui_debounce_tx {
                let _ = tx.send(UiDebounceMsg::CancelHover);
            }
            return changed;
        }
        match self.hover_target_at_cursor(x, y) {
            Some((buffer_id, pane_id, kind, path, line, col)) => {
                if !self.lsp_ready_for_kind(kind) {
                    self.hover_generation.fetch_add(1, Ordering::AcqRel);
                    if let Some(tx) = &self.ui_debounce_tx {
                        let _ = tx.send(UiDebounceMsg::CancelHover);
                    }
                    return changed;
                }
                let generation = self.hover_generation.fetch_add(1, Ordering::AcqRel) + 1;
                if let Some(old) = self.active_hover_request.take() {
                    self.lsp_manager.cancel_request(old.kind, old.request_id);
                }
                if let Some(tx) = &self.ui_debounce_tx {
                    let _ = tx.send(UiDebounceMsg::Hover {
                        generation,
                        kind,
                        path,
                        buffer_id,
                        pane_id,
                        line,
                        col,
                        delay_ms: self.config.lsp.hover_delay_ms,
                    });
                }
            }
            None => {
                self.hover_generation.fetch_add(1, Ordering::AcqRel);
                if let Some(old) = self.active_hover_request.take() {
                    self.lsp_manager.cancel_request(old.kind, old.request_id);
                }
                if let Some(tx) = &self.ui_debounce_tx {
                    let _ = tx.send(UiDebounceMsg::CancelHover);
                }
            }
        }
        changed
    }

    fn handle_completion_after_edit(&mut self, typed_char: Option<char>) {
        if self.code_action_popup.is_visible() {
            self.code_action_popup.close();
        }
        if self.hover_tooltip.visible {
            self.dismiss_hover_tooltip();
        }
        let active_buf = self.layout.active_buffer_id();
        if self.completion_popup.visible {
            if self.completion_popup.buffer_id != Some(active_buf) {
                self.dismiss_completion_popup();
                return;
            }
            let (line, _) = self.active_doc().line_col();
            if line != self.completion_popup.trigger_origin.0 {
                self.dismiss_completion_popup();
                return;
            }
            let query = self.active_identifier_prefix();
            self.completion_popup.set_query(&query);
            let is_trigger = typed_char.is_some_and(|c| {
                self.active_lsp_kind()
                    .is_some_and(|kind| self.is_trigger_char(kind, c))
            });
            if typed_char.is_some()
                && (self.completion_popup.is_incomplete || is_trigger)
                && self.config.lsp.auto_complete
            {
                self.request_completion_scheduled(Some(80));
            }
            return;
        }
        let Some(c) = typed_char else {
            return;
        };
        if !self.config.lsp.auto_complete {
            return;
        }
        let Some((_, _, kind, _)) = self.active_buffer_lsp_context() else {
            return;
        };
        if !self.lsp_ready_for_kind(kind) {
            return;
        }
        let trigger = self.is_trigger_char(kind, c);
        let identifier = c.is_alphanumeric() || c == '_';
        if trigger || identifier {
            self.request_completion_scheduled(Some(80));
        }
    }

    fn handle_cursor_move_after_edit(&mut self) {
        if self.hover_tooltip.visible {
            self.dismiss_hover_tooltip();
        }
        if !self.completion_popup.visible {
            return;
        }
        let active_buf = self.layout.active_buffer_id();
        if self.completion_popup.buffer_id != Some(active_buf) {
            self.dismiss_completion_popup();
            return;
        }
        let (line, _) = self.active_doc().line_col();
        if line != self.completion_popup.trigger_origin.0 {
            self.dismiss_completion_popup();
            return;
        }
        let query = self.active_identifier_prefix();
        self.completion_popup.set_query(&query);
    }

    fn current_nav_location(&self) -> Option<NavLocation> {
        let doc = self.active_doc();
        let path = doc.path()?.to_path_buf();
        let (line, col) = doc.line_col();
        Some(NavLocation {
            path,
            line,
            col,
            scroll_y: self.get_active_scroll_y(),
            pane_id: Some(self.layout.active_pane_index()),
        })
    }

    fn record_nav_origin(&mut self) {
        if let Some(loc) = self.current_nav_location() {
            self.nav_history.push(loc);
        }
    }

    fn navigate_history(&mut self, back: bool) {
        let Some(current) = self.current_nav_location() else {
            return;
        };
        let (target, skipped) = {
            let buffers = &self.buffers;
            let is_readable = |loc: &NavLocation| {
                buffers.find_by_path(&loc.path).is_some()
                    || std::fs::File::open(&loc.path).is_ok()
            };
            if back {
                self.nav_history.go_back_skipping(current, is_readable)
            } else {
                self.nav_history.go_forward_skipping(current, is_readable)
            }
        };
        if skipped > 0 {
            self.set_status_flash(
                format!("Skipped {skipped} missing history file(s)"),
                Duration::from_secs(3),
            );
        }
        let Some(loc) = target else {
            return;
        };
        if let Some(pane_id) = loc.pane_id
            && self.layout.is_split()
            && pane_id < 2
            && self.layout.active_pane_index() != pane_id
        {
            self.save_active_pane_view_state();
            self.layout.focus_pane(pane_id);
        }
        let same_file = self
            .active_doc()
            .path()
            .is_some_and(|p| normalize_path(p) == normalize_path(&loc.path));
        if !same_file && !self.open_document_path(&loc.path, false) {
            self.set_status_flash(
                format!("Cannot open {}", loc.path.display()),
                Duration::from_secs(3),
            );
            return;
        }
        let total_lines = {
            let doc = self.active_doc_mut();
            doc.set_cursor_line_col(loc.line, loc.col);
            doc.len_lines()
        };
        let scroll = if loc.scroll_y.is_finite() && loc.scroll_y > 0.0 {
            loc.scroll_y
        } else {
            0.0
        };
        let _ = total_lines;
        self.set_active_scroll_y(scroll);
        self.focus_target = FocusTarget::Editor;
        self.update_window_title();
        self.request_redraw();
    }

    fn navigate_back(&mut self) {
        self.navigate_history(true);
    }

    fn navigate_forward(&mut self) {
        self.navigate_history(false);
    }

    fn refs_visible_rows(&mut self) -> usize {
        let metrics = self.current_layout_metrics();
        let top = self.sidebar_content_top_y_px(&metrics);
        ProjectSearchLayout::compute_refs_below_y(&self.refs, &metrics, top)
            .map_or(0, |l| l.max_visible_rows)
    }

    fn clamp_refs_scroll(&mut self) {
        let vis = self.refs_visible_rows();
        self.refs.clamp_scroll(vis);
    }

    fn refs_status_label(&self) -> String {
        if let Some(err) = self.refs.error() {
            return err.to_string();
        }
        if self.refs.is_searching() {
            return "Finding references...".to_string();
        }
        let total = self.refs.total_matches();
        let files = self.refs.files_matched();
        if total == 0 {
            return "No references".to_string();
        }
        format!("{total} refs in {files} files")
    }

    fn cancel_pending_references(&mut self) {
        if let Some(p) = self.pending_references.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
    }

    fn cancel_pending_rename_requests(&mut self) {
        if let Some(p) = self.pending_prepare_rename.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
        if let Some(p) = self.pending_rename.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
    }

    fn cancel_pending_symbols(&mut self) {
        if let Some(p) = self.pending_symbols.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
    }

    fn build_reference_groups(&self, locations: Vec<ReferenceLocation>) -> Vec<FileSearchGroup> {
        let mut by_path: HashMap<PathBuf, Vec<ReferenceLocation>> = HashMap::new();
        for loc in locations {
            by_path
                .entry(normalize_path(&loc.path))
                .or_default()
                .push(loc);
        }
        let root = self.workspace_index.root();
        let mut groups: Vec<FileSearchGroup> = by_path
            .into_iter()
            .map(|(path, mut locs)| {
                locs.sort_by_key(|l| (l.line, l.col_start, l.col_end));
                let relative_path = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                let mut matches = Vec::with_capacity(locs.len());
                for loc in locs {
                    let line_text = if let Some(id) = self.buffers.find_by_path(&path) {
                        self.buffers
                            .get(id)
                            .and_then(|doc| doc.line_str(loc.line))
                            .unwrap_or_default()
                    } else {
                        lumen_core::read_line_preview(&path, loc.line, usize::MAX)
                    };
                    let (preview, range) =
                        make_line_preview(&line_text, loc.col_start, loc.col_end, 160);
                    matches.push(SearchHit {
                        line: loc.line,
                        col_start: loc.col_start,
                        col_end: loc.col_end,
                        byte_line_preview: preview,
                        preview_match_range: range,
                    });
                }
                FileSearchGroup {
                    path,
                    relative_path,
                    matches,
                }
            })
            .collect();
        groups.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        groups
    }

    fn trigger_find_references(&mut self) {
        let Some((buffer_id, _pane_id, kind, path)) = self.active_buffer_lsp_context() else {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            return;
        };
        if !self.lsp_ready_for_kind(kind) {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            return;
        }
        if !self.lsp_manager.supports_references(kind) {
            self.set_error_flash("Find references not supported by server", Duration::from_secs(4));
            return;
        }
        self.dismiss_lsp_popups();
        let (line, col_chars, query) = {
            let doc = self.active_doc();
            let (line, col) = doc.line_col();
            let line_str = doc.line_str(line).unwrap_or_default();
            let chars: Vec<char> = line_str.chars().collect();
            let pos = col.min(chars.len());
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let probe = if pos < chars.len() && is_word(chars[pos]) {
                pos
            } else if pos > 0 && is_word(chars[pos - 1]) {
                pos - 1
            } else {
                pos.saturating_sub(1)
            };
            let mut start = probe;
            while start > 0 && is_word(chars[start - 1]) {
                start -= 1;
            }
            let mut end = probe + 1;
            while end < chars.len() && is_word(chars[end]) {
                end += 1;
            }
            let word: String = if probe < chars.len() && is_word(chars[probe]) {
                chars[start..end].iter().collect()
            } else {
                String::new()
            };
            (line, col, word)
        };
        self.cancel_pending_references();
        let generation = self.references_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let query = if query.is_empty() {
            "references".to_string()
        } else {
            query
        };
        let _ = self.refs.set_query(&query);
        let state_generation = self.refs.begin_search();
        let changed = !self.editor_view.sidebar_visible();
        self.config.ui.sidebar_visible = true;
        self.editor_view
            .set_sidebar(true, self.config.ui.sidebar_width);
        self.sidebar_mode = SidebarMode::Refs;
        self.focus_target = FocusTarget::ProjectSearchResults;
        self.clamp_sidebar_scroll();
        self.clamp_all_pane_scrolls();
        self.sync_terminal_pty_size();
        if changed {
            self.persist_config_if_safe();
        }
        if let Some(request_id) = self
            .lsp_manager
            .route_references(&path, line, col_chars, true)
        {
            self.pending_references = Some(PendingReferencesRequest {
                kind,
                request_id,
                generation,
                buffer_id,
            });
            self.request_redraw();
        } else {
            let _ = self.refs.apply_progress(
                state_generation,
                Vec::new(),
                true,
                false,
                Some("Failed to request references".to_string()),
            );
            self.request_redraw();
        }
    }

    fn apply_references_result(
        &mut self,
        generation: u64,
        _buffer_id: BufferId,
        locations: Vec<ReferenceLocation>,
        error: Option<String>,
    ) {
        if generation != self.references_generation.load(Ordering::Acquire) {
            return;
        }
        let state_generation = self.refs.generation();
        if let Some(err) = error {
            let _ = self
                .refs
                .apply_progress(state_generation, Vec::new(), true, false, Some(err));
            self.set_error_flash("Find references failed", Duration::from_secs(4));
        } else {
            let groups = self.build_reference_groups(locations);
            self.refs
                .apply_progress(state_generation, groups, true, false, None);
        }
        self.clamp_refs_scroll();
        self.request_redraw();
    }

    fn open_goto_line_palette(&mut self) {
        self.dismiss_lsp_popups();
        self.update_palette_rows_limit();
        if self.palette.is_open() && self.palette.mode() == PaletteMode::GoToLine {
            self.restore_goto_line_origin();
            self.palette.close();
            return;
        }
        self.goto_line_origin = self.current_nav_location();
        self.palette
            .open(PaletteMode::GoToLine, &mut self.workspace_index);
    }

    fn preview_goto_line(&mut self, line1: usize, col1: Option<usize>) {
        let total_lines = {
            let doc = self.active_doc_mut();
            let line_idx = line1
                .saturating_sub(1)
                .min(doc.len_lines().saturating_sub(1));
            let col_chars = col1
                .map(|c| c.saturating_sub(1))
                .unwrap_or(0)
                .min(doc.line_len_chars(line_idx));
            doc.set_cursor_line_col(line_idx, col_chars);
            doc.len_lines()
        };
        let line_idx = self.active_doc().line_col().0;
        let pane_rect = self.active_pane_rect();
        let centered = self
            .editor_view
            .center_on_line_in_pane(&pane_rect, line_idx, total_lines);
        self.set_active_scroll_y(centered);
        self.update_window_title();
    }

    fn restore_goto_line_origin(&mut self) {
        let Some(origin) = self.goto_line_origin.take() else {
            return;
        };
        let same_file = self
            .active_doc()
            .path()
            .is_some_and(|p| normalize_path(p) == normalize_path(&origin.path));
        if same_file {
            self.active_doc_mut()
                .set_cursor_line_col(origin.line, origin.col);
            let scroll = if origin.scroll_y.is_finite() && origin.scroll_y > 0.0 {
                origin.scroll_y
            } else {
                0.0
            };
            self.set_active_scroll_y(scroll);
            self.update_window_title();
        }
    }

    fn commit_goto_line(&mut self, line1: usize, col1: Option<usize>) {
        if let Some(origin) = self.goto_line_origin.take() {
            self.nav_history.push(origin);
        }
        self.preview_goto_line(line1, col1);
        self.focus_target = FocusTarget::Editor;
        self.request_redraw();
    }

    fn sync_palette_aux_state(&mut self, prev_mode: PaletteMode) {
        if self.palette.is_open() && self.palette.mode() == PaletteMode::GoToLine {
            if self.goto_line_origin.is_none() {
                self.goto_line_origin = self.current_nav_location();
            }
            if let Ok((line, col)) = self.palette.goto_line_target() {
                self.preview_goto_line(line, col);
            }
        } else if prev_mode == PaletteMode::GoToLine {
            self.restore_goto_line_origin();
        }

        if self.palette.is_open() && self.palette.mode() == PaletteMode::Symbols {
            let active_buf = self.layout.active_buffer_id();
            if self.palette_symbols_buffer != Some(active_buf) {
                self.palette_symbols_buffer = None;
                self.fetch_palette_symbols();
            }
        } else if prev_mode == PaletteMode::Symbols {
            self.palette_symbols_buffer = None;
            if let Some(p) = self.pending_symbols.take() {
                self.lsp_manager.cancel_request(p.kind, p.request_id);
                self.symbols_generation.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    fn open_symbols_palette(&mut self) {
        self.dismiss_lsp_popups();
        self.update_palette_rows_limit();
        self.palette_symbols_buffer = None;
        self.palette
            .open(PaletteMode::Symbols, &mut self.workspace_index);
        self.fetch_palette_symbols();
    }

    fn fetch_palette_symbols(&mut self) {
        if !self.palette.is_open() || self.palette.mode() != PaletteMode::Symbols {
            return;
        }
        let Some((buffer_id, _pane_id, kind, path)) = self.active_buffer_lsp_context() else {
            self.palette.set_symbols(Vec::new());
            self.palette.set_symbols_hint(Some(
                "LSP off — press Ctrl+Shift+L to load symbols".to_string(),
            ));
            self.palette_symbols_buffer = Some(self.layout.active_buffer_id());
            return;
        };
        if !self.lsp_ready_for_kind(kind) {
            self.palette.set_symbols(Vec::new());
            self.palette.set_symbols_hint(Some(
                "LSP off — press Ctrl+Shift+L to load symbols".to_string(),
            ));
            self.palette_symbols_buffer = Some(buffer_id);
            return;
        }
        if !self.lsp_manager.supports_document_symbols(kind) {
            self.palette.set_symbols(Vec::new());
            self.palette.set_symbols_hint(Some(
                "Document symbols not supported by server".to_string(),
            ));
            self.palette_symbols_buffer = Some(buffer_id);
            return;
        }
        self.cancel_pending_symbols();
        let generation = self.symbols_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.palette.set_symbols(Vec::new());
        self.palette.set_symbols_loading(true);
        self.palette_symbols_buffer = Some(buffer_id);
        if let Some(request_id) = self.lsp_manager.route_document_symbols(&path) {
            self.pending_symbols = Some(PendingSymbolsRequest {
                kind,
                request_id,
                generation,
                buffer_id,
            });
        } else {
            self.palette.set_symbols_hint(Some(
                "LSP off — press Ctrl+Shift+L to load symbols".to_string(),
            ));
        }
    }

    fn apply_document_symbols_result(
        &mut self,
        generation: u64,
        _buffer_id: BufferId,
        symbols: Vec<OutlineSymbol>,
        error: Option<String>,
    ) {
        if generation != self.symbols_generation.load(Ordering::Acquire) {
            return;
        }
        if !self.palette.is_open() || self.palette.mode() != PaletteMode::Symbols {
            return;
        }
        if let Some(err) = error {
            self.palette.set_symbols(Vec::new());
            self.palette.set_symbols_hint(Some(err));
        } else {
            self.palette.set_symbols(symbols);
        }
        self.request_redraw();
    }

    fn open_symbol_from_palette(&mut self, line: usize, col_utf16: u32) {
        self.record_nav_origin();
        let total_lines = {
            let doc = self.active_doc_mut();
            let line_idx = line.min(doc.len_lines().saturating_sub(1));
            let line_str = doc.line_str(line_idx).unwrap_or_default();
            let col = utf16_to_char_col(&line_str, col_utf16);
            doc.set_cursor_line_col(line_idx, col);
            doc.len_lines()
        };
        let line_idx = self.active_doc().line_col().0;
        let pane_rect = self.active_pane_rect();
        let centered = self
            .editor_view
            .center_on_line_in_pane(&pane_rect, line_idx, total_lines);
        self.set_active_scroll_y(centered);
        self.focus_target = FocusTarget::Editor;
        self.update_window_title();
        self.request_redraw();
    }

    fn local_word_range_for(doc: &Document, line: usize, col_chars: usize) -> Option<RangeDto> {
        let line_str = doc.line_str(line)?;
        let chars: Vec<char> = line_str.chars().collect();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let pos = col_chars.min(chars.len());
        let probe = if pos < chars.len() && is_word(chars[pos]) {
            pos
        } else if pos > 0 && is_word(chars[pos - 1]) {
            pos - 1
        } else {
            return None;
        };
        let mut start = probe;
        while start > 0 && is_word(chars[start - 1]) {
            start -= 1;
        }
        let mut end = probe + 1;
        while end < chars.len() && is_word(chars[end]) {
            end += 1;
        }
        Some(RangeDto {
            start_line: line as u32,
            start_character: char_col_to_utf16(&line_str, start),
            end_line: line as u32,
            end_character: char_col_to_utf16(&line_str, end),
        })
    }

    fn slice_for_range(doc: &Document, range: RangeDto) -> String {
        if range.start_line != range.end_line {
            return String::new();
        }
        let Some(line_str) = doc.line_str(range.start_line as usize) else {
            return String::new();
        };
        let start = utf16_to_char_col(&line_str, range.start_character);
        let end = utf16_to_char_col(&line_str, range.end_character).max(start);
        line_str.chars().skip(start).take(end - start).collect()
    }

    fn start_rename_symbol(&mut self) {
        self.dismiss_lsp_popups();
        let Some((buffer_id, pane_id, kind, path)) = self.active_buffer_lsp_context() else {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            return;
        };
        if !self.lsp_ready_for_kind(kind) {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            return;
        }
        if !self.lsp_manager.supports_rename(kind) {
            self.set_error_flash("Rename not supported by language server", Duration::from_secs(4));
            return;
        }
        let (line, col_chars) = {
            let doc = self.active_doc();
            doc.line_col()
        };
        self.cancel_pending_rename_requests();
        let generation = self.rename_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if self.lsp_manager.supports_prepare_rename(kind) {
            if let Some(request_id) = self.lsp_manager.route_prepare_rename(&path, line, col_chars)
            {
                self.pending_prepare_rename = Some(PendingPrepareRenameRequest {
                    kind,
                    request_id,
                    generation,
                    buffer_id,
                    pane_id,
                    line,
                    col: col_chars,
                });
                self.rename_popup.close();
            } else {
                self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            }
        } else {
            let doc = self.active_doc();
            let Some(range) = Self::local_word_range_for(doc, line, col_chars) else {
                self.set_error_flash("No symbol to rename at cursor", Duration::from_secs(4));
                return;
            };
            let text = Self::slice_for_range(doc, range);
            self.rename_popup.open(
                buffer_id,
                pane_id,
                range.start_line as usize,
                range.start_character,
                Some(range),
                text,
                generation,
                false,
            );
            self.request_redraw();
        }
    }

    fn apply_prepare_rename_result(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        line: usize,
        col_chars: usize,
        range: Option<RangeDto>,
        placeholder: Option<String>,
        error: Option<String>,
    ) {
        if generation != self.rename_generation.load(Ordering::Acquire) {
            return;
        }
        if let Some(err) = error {
            self.rename_popup.close();
            self.set_error_flash(format!("Rename rejected: {err}"), Duration::from_secs(5));
            self.request_redraw();
            return;
        }
        let Some(doc) = self.buffers.get(buffer_id) else {
            return;
        };
        let fallback_range = Self::local_word_range_for(doc, line, col_chars);
        let target_range = range.or(fallback_range);
        let Some(target_range) = target_range else {
            self.set_error_flash("No symbol to rename at cursor", Duration::from_secs(4));
            return;
        };
        let initial = placeholder
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| Self::slice_for_range(doc, target_range));
        self.rename_popup.open(
            buffer_id,
            pane_id,
            target_range.start_line as usize,
            target_range.start_character,
            Some(target_range),
            initial,
            generation,
            false,
        );
        self.request_redraw();
    }

    fn dispatch_rename(&mut self) {
        let new_name = self.rename_popup.input.trim().to_string();
        if new_name.is_empty() {
            self.rename_popup.set_error("Name cannot be empty");
            self.request_redraw();
            return;
        }
        if self.pending_rename.is_some() {
            return;
        }
        let Some(buffer_id) = self.rename_popup.buffer_id else {
            return;
        };
        let Some(doc) = self.buffers.get(buffer_id) else {
            self.rename_popup.close();
            return;
        };
        let Some(path) = doc.path().map(Path::to_path_buf) else {
            self.rename_popup.set_error("Cannot rename in an untitled buffer");
            self.request_redraw();
            return;
        };
        let Some(kind) = server_kind_for_path(&path) else {
            self.rename_popup.set_error("No language server for this file");
            self.request_redraw();
            return;
        };
        let line = self.rename_popup.target_line;
        let line_str = doc.line_str(line).unwrap_or_default();
        let col_chars = utf16_to_char_col(&line_str, self.rename_popup.target_utf16_col);
        self.cancel_pending_rename_requests();
        let generation = self.rename_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(request_id) = self
            .lsp_manager
            .route_rename(&path, line, col_chars, &new_name)
        {
            let _ = buffer_id;
            self.pending_rename = Some(PendingRenameRequest {
                kind,
                request_id,
                generation,
                new_name,
            });
            self.request_redraw();
        } else {
            self.rename_popup.set_error("LSP not ready");
            self.request_redraw();
        }
    }

    fn write_text_atomic_sibling(path: &Path, content: &str) -> std::io::Result<()> {
        use std::io::Write as _;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid path"))?
            .to_string_lossy()
            .into_owned();
        let pid = std::process::id();
        static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
        let (mut file, tmp_path) = loop {
            let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".{file_name}.tmp.{pid}.{counter}"));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => break (f, candidate),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let res = (|| -> std::io::Result<()> {
            file.write_all(content.as_bytes())?;
            file.flush()?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp_path, meta.permissions());
        }
        if let Err(e) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        Ok(())
    }

    fn apply_workspace_edit_pipeline(
        &mut self,
        edits_by_path: &[(PathBuf, Vec<Utf16TextEdit>)],
        unsupported_ops: &[String],
    ) -> Result<(usize, usize, usize), String> {
        if !unsupported_ops.is_empty() {
            return Err(format!(
                "unsupported file operations ({})",
                unsupported_ops.join(", ")
            ));
        }
        // Phase 1: validate all files before mutating anything.
        let open_by_path: HashMap<PathBuf, BufferId> = self
            .buffers
            .iter()
            .filter_map(|(id, doc)| doc.path().map(|p| (normalize_path(p), id)))
            .collect();
        let mut open_edits: Vec<(BufferId, PathBuf, Vec<Utf16TextEdit>)> = Vec::new();
        let mut disk_edits: Vec<(PathBuf, Vec<Utf16TextEdit>)> = Vec::new();
        for (path, edits) in edits_by_path {
            if edits.is_empty() {
                continue;
            }
            let norm = normalize_path(path);
            if let Some(&buf_id) = open_by_path.get(&norm) {
                let Some(doc) = self.buffers.get(buf_id) else {
                    continue;
                };
                let mut probe = doc.clone();
                probe
                    .apply_batch_utf16_edits(edits.clone())
                    .map_err(|e| format!("invalid edit in {}: {e}", path.display()))?;
                open_edits.push((buf_id, path.clone(), edits.clone()));
            } else {
                let content = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                apply_utf16_edits_to_str(&content, edits)
                    .map_err(|e| format!("invalid edit in {}: {e}", path.display()))?;
                disk_edits.push((path.clone(), edits.clone()));
            }
        }
        // Phase 2: apply validated edits.
        let total_edits: usize = edits_by_path.iter().map(|(_, e)| e.len()).sum();
        let total_files = edits_by_path.len();
        let mut open_mutated = 0usize;
        for (buf_id, path, edits) in open_edits {
            let result = {
                let Some(doc) = self.buffers.get_mut(buf_id) else {
                    continue;
                };
                doc.apply_batch_utf16_edits(edits)
            };
            result.map_err(|e| format!("apply failed for {}: {e}", path.display()))?;
            open_mutated += 1;
            if let Some(doc) = self.buffers.get(buf_id) {
                self.layout.clamp_pane_views(buf_id, doc);
            }
            let text = self.buffers.get(buf_id).map(Document::text);
            if let Some(text) = text {
                self.lsp_manager.route_did_change(&path, &text);
            }
            self.recompute_git_diff_in_memory(buf_id);
        }
        for (path, edits) in disk_edits {
            let content = std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let updated = apply_utf16_edits_to_str(&content, &edits)
                .map_err(|e| format!("invalid edit in {}: {e}", path.display()))?;
            Self::write_text_atomic_sibling(&path, &updated)
                .map_err(|e| format!("write failed for {}: {e}", path.display()))?;
        }
        self.clamp_all_pane_scrolls();
        self.file_tree.refresh();
        self.clamp_file_tree_scroll();
        self.workspace_index.rescan();
        self.update_window_title();
        self.request_redraw();
        Ok((total_edits, total_files, open_mutated))
    }

    fn apply_rename_result(
        &mut self,
        generation: u64,
        new_name: String,
        edits_by_path: Vec<(PathBuf, Vec<Utf16TextEdit>)>,
        unsupported_ops: Vec<String>,
        error: Option<String>,
    ) {
        if generation != self.rename_generation.load(Ordering::Acquire) {
            return;
        }
        if let Some(err) = error {
            self.rename_popup.set_error(err.clone());
            self.set_error_flash(format!("Rename failed: {err}"), Duration::from_secs(5));
            self.request_redraw();
            return;
        }
        let (total_edits, total_files, open_mutated) = match self.apply_workspace_edit_pipeline(
            &edits_by_path,
            &unsupported_ops,
        ) {
            Ok(v) => v,
            Err(err) => {
                self.set_error_flash(format!("Rename aborted: {err}"), Duration::from_secs(6));
                self.rename_popup.close();
                self.request_redraw();
                return;
            }
        };
        self.rename_popup.close();
        let suffix = if open_mutated > 0 {
            " — Ctrl+S to save open buffers"
        } else {
            ""
        };
        self.set_status_flash(
            format!(
                "Renamed to '{}' ({} edits in {} files{})",
                new_name, total_edits, total_files, suffix
            ),
            Duration::from_secs(6),
        );
        self.request_redraw();
    }

    fn cancel_pending_formatting(&mut self) {
        if let Some(p) = self.pending_formatting.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
    }

    fn dispatch_formatting(&mut self, save_after: bool) -> bool {
        let Some((buffer_id, _pane_id, kind, path)) = self.active_buffer_lsp_context() else {
            if !save_after {
                self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            }
            return false;
        };
        if !self.lsp_ready_for_kind(kind) {
            if !save_after {
                self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            }
            return false;
        }
        if !self.lsp_manager.supports_formatting(kind) {
            if !save_after {
                self.set_error_flash("Formatting unavailable for this server", Duration::from_secs(4));
            }
            return false;
        }
        self.cancel_pending_formatting();
        let doc_revision = self
            .buffers
            .get(buffer_id)
            .map(|d| d.undo_history().revision())
            .unwrap_or(0);
        let generation = self.formatting_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let tab_size = self.config.editor.tab_size.clamp(1, 16) as u32;
        let timeout_ms = self.config.editor.format_timeout_ms;
        let Some(request_id) = self.lsp_manager.route_formatting(
            &path,
            tab_size,
            self.config.editor.insert_spaces,
            timeout_ms,
        ) else {
            if !save_after {
                self.set_error_flash("LSP not ready", Duration::from_secs(4));
            }
            return false;
        };
        self.pending_formatting = Some(PendingFormattingRequest {
            kind,
            request_id,
            generation,
            buffer_id,
            doc_revision,
            save_after,
        });
        self.set_status_flash("Formatting...", Duration::from_secs(10));
        self.request_redraw();
        true
    }

    fn save_buffer_with_note(&mut self, buffer_id: BufferId, note: Option<String>) {
        let save_res = match self.buffers.get_mut(buffer_id) {
            Some(doc) => doc.save_file(),
            None => return,
        };
        match save_res {
            Ok(()) => {
                let saved_path = self
                    .buffers
                    .get(buffer_id)
                    .and_then(|d| d.path().map(Path::to_path_buf));
                let saved_text = self.buffers.get(buffer_id).map(Document::text);
                if let (Some(path), Some(text)) = (saved_path.as_deref(), saved_text.as_deref()) {
                    self.lsp_manager.route_did_save(path, Some(text));
                }
                self.refresh_git_branch();
                self.request_git_head_for_buffer(buffer_id);
                self.file_tree.refresh();
                self.clamp_file_tree_scroll();
                self.workspace_index.rescan();
                let is_config_file = saved_path.as_deref().is_some_and(|p| {
                    self.effective_config_path()
                        .is_some_and(|cp| normalize_path(p) == normalize_path(&cp))
                });
                if is_config_file {
                    self.reload_and_apply_config();
                } else {
                    let name = self
                        .buffers
                        .get(buffer_id)
                        .map(|d| d.file_name().to_string())
                        .unwrap_or_else(|| "file".to_string());
                    let msg = note.unwrap_or_else(|| format!("Saved {name}"));
                    self.set_status_flash(msg, Duration::from_secs(3));
                }
            }
            Err(err) => {
                eprintln!("lumen: failed to save file: {err}");
                self.set_error_flash(format!("Save failed: {err}"), Duration::from_secs(5));
            }
        }
        self.update_window_title();
        self.request_redraw();
    }

    fn apply_format_result(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        doc_revision: usize,
        save_after: bool,
        edits: Vec<Utf16TextEdit>,
        timed_out: bool,
        error: Option<String>,
    ) {
        if generation != self.formatting_generation.load(Ordering::Acquire) {
            return;
        }
        let Some((current_revision, path)) = self.buffers.get(buffer_id).and_then(|doc| {
            Some((
                doc.undo_history().revision(),
                doc.path().map(Path::to_path_buf),
            ))
        }) else {
            return;
        };
        if timed_out || error.is_some() {
            if timed_out {
                if save_after {
                    self.save_buffer_with_note(
                        buffer_id,
                        Some("Saved (format timed out)".to_string()),
                    );
                } else {
                    self.set_error_flash("Format timed out", Duration::from_secs(4));
                }
            } else {
                let err = error.unwrap_or_else(|| "format failed".to_string());
                self.set_error_flash(format!("Format failed: {err}"), Duration::from_secs(5));
                if save_after {
                    self.save_buffer_with_note(
                        buffer_id,
                        Some("Saved (format failed)".to_string()),
                    );
                }
            }
            self.request_redraw();
            return;
        }
        if current_revision != doc_revision {
            if save_after {
                self.save_buffer_with_note(
                    buffer_id,
                    Some("Saved (format skipped: buffer changed)".to_string()),
                );
            } else {
                self.set_error_flash("Format skipped: buffer changed", Duration::from_secs(4));
            }
            self.request_redraw();
            return;
        }
        if edits.is_empty() {
            if save_after {
                self.save_buffer_with_note(buffer_id, None);
            } else {
                self.set_status_flash("Already formatted", Duration::from_secs(2));
            }
            self.request_redraw();
            return;
        }
        let saved_scroll = if buffer_id == self.layout.active_buffer_id() {
            self.get_active_scroll_y()
        } else {
            0.0
        };
        let apply_res = {
            let Some(doc) = self.buffers.get_mut(buffer_id) else {
                return;
            };
            doc.collapse_to_primary_cursor();
            doc.apply_batch_utf16_edits(edits)
        };
        if let Err(err) = apply_res {
            self.set_error_flash(format!("Format apply failed: {err}"), Duration::from_secs(5));
            if save_after {
                self.save_buffer_with_note(buffer_id, Some("Saved (format failed)".to_string()));
            }
            self.request_redraw();
            return;
        }
        if let Some(doc) = self.buffers.get(buffer_id) {
            self.layout.clamp_pane_views(buffer_id, doc);
        }
        if buffer_id == self.layout.active_buffer_id() {
            self.set_active_scroll_y(saved_scroll);
        }
        if let Some(path) = path {
            let text = self.buffers.get(buffer_id).map(Document::text);
            if let Some(text) = text {
                self.lsp_manager.route_did_change(&path, &text);
            }
        }
        self.recompute_git_diff_in_memory(buffer_id);
        self.update_window_title();
        if save_after {
            self.save_buffer_with_note(buffer_id, Some("Saved (formatted)".to_string()));
        } else {
            self.set_status_flash("Formatted", Duration::from_secs(3));
        }
        self.request_redraw();
    }

    fn code_action_popup_layout_for(&self) -> Option<CompletionPopupLayout> {
        if !self.code_action_popup.visible {
            return None;
        }
        let metrics = self.current_layout_metrics();
        let pane_idx = self
            .code_action_popup
            .pane_id
            .min(1)
            .min(metrics.pane_count.saturating_sub(1));
        let pane = metrics.panes[pane_idx];
        let doc = self.buffers.get(self.code_action_popup.buffer_id?)?;
        let (line, col) = primary_line_col(doc);
        let anchor = self
            .caret_rect_px_for_pane(pane_idx, line, col)
            .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 2.0, 18.0]);
        Some(
            self.code_action_popup
                .layout(anchor, pane.editor, metrics.scale_factor),
        )
    }

    fn cancel_pending_code_actions(&mut self) {
        if let Some(p) = self.pending_code_actions.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
        if let Some(p) = self.pending_resolve_action.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
        if let Some(p) = self.pending_execute_command.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
    }

    fn trigger_code_actions(&mut self) {
        self.dismiss_lsp_popups();
        let Some((buffer_id, pane_id, kind, path)) = self.active_buffer_lsp_context() else {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            return;
        };
        if !self.lsp_ready_for_kind(kind) {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
            return;
        }
        if !self.lsp_manager.supports_code_actions(kind) {
            self.set_error_flash("Code actions unavailable for this server", Duration::from_secs(4));
            return;
        }
        let (start_line, start_col, end_line, end_col, diagnostics) = {
            let doc = self.active_doc();
            let primary = doc.primary_selection();
            let (start_char, end_char) = if primary.is_empty() {
                let (line, _) = primary_line_col(doc);
                let line_start = doc.rope().line_to_char(line);
                (line_start, line_start + doc.line_len_chars(line))
            } else {
                primary.range()
            };
            let rope = doc.rope();
            let start_line = rope.char_to_line(start_char.min(doc.len_chars()));
            let start_col = start_char.min(doc.len_chars()) - rope.line_to_char(start_line);
            let end_line = rope.char_to_line(end_char.min(doc.len_chars()));
            let end_col = end_char.min(doc.len_chars()) - rope.line_to_char(end_line);
            let doc_path = doc.path();
            let mut diagnostics = Vec::new();
            if let Some(p) = doc_path {
                for item in self.lsp_ui.diagnostics_for_path(p) {
                    let same_or_overlap = item.line >= start_line
                        && item.line <= end_line
                        && (item.line > start_line || item.col_end == usize::MAX || item.col_end >= start_col)
                        && (item.line < end_line || item.col_start <= end_col);
                    if !same_or_overlap {
                        continue;
                    }
                    let Some(line_str) = doc.line_str(item.line) else {
                        continue;
                    };
                    let line_chars = line_str.chars().count();
                    let s_col = item.col_start.min(line_chars);
                    let e_col = if item.col_end == usize::MAX {
                        line_chars
                    } else {
                        item.col_end.clamp(s_col, line_chars)
                    };
                    diagnostics.push(lsp_types::Diagnostic {
                        range: lsp_types::Range::new(
                            lsp_types::Position::new(
                                item.line as u32,
                                char_col_to_utf16(&line_str, s_col),
                            ),
                            lsp_types::Position::new(
                                item.line as u32,
                                char_col_to_utf16(&line_str, e_col),
                            ),
                        ),
                        severity: Some(match item.severity {
                            lumen_core::DiagnosticSeverity::Error => lsp_types::DiagnosticSeverity::ERROR,
                            lumen_core::DiagnosticSeverity::Warning => lsp_types::DiagnosticSeverity::WARNING,
                            lumen_core::DiagnosticSeverity::Info => lsp_types::DiagnosticSeverity::INFORMATION,
                            lumen_core::DiagnosticSeverity::Hint => lsp_types::DiagnosticSeverity::HINT,
                        }),
                        code: None,
                        code_description: None,
                        source: Some("lumen".to_string()),
                        message: item.message.clone(),
                        related_information: None,
                        tags: None,
                        data: None,
                    });
                }
            }
            (start_line, start_col, end_line, end_col, diagnostics)
        };
        let generation = self.code_actions_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(request_id) = self.lsp_manager.route_code_actions(
            &path,
            start_line,
            start_col,
            end_line,
            end_col,
            diagnostics,
        ) {
            self.pending_code_actions = Some(PendingCodeActionsRequest {
                kind,
                request_id,
                generation,
                buffer_id,
                pane_id,
            });
            self.set_status_flash("Loading code actions...", Duration::from_secs(3));
            self.request_redraw();
        } else {
            self.set_error_flash("LSP off — press Ctrl+Shift+L", Duration::from_secs(4));
        }
    }

    fn apply_code_actions_result(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        actions: Vec<CodeActionItem>,
        error: Option<String>,
    ) {
        if generation != self.code_actions_generation.load(Ordering::Acquire) {
            return;
        }
        if let Some(err) = error {
            self.code_action_popup.close();
            self.set_error_flash(format!("Code actions failed: {err}"), Duration::from_secs(5));
            self.request_redraw();
            return;
        }
        if actions.is_empty() {
            self.code_action_popup.close();
            self.set_status_flash("No code actions available", Duration::from_secs(3));
            self.request_redraw();
            return;
        }
        self.dismiss_completion_popup();
        self.dismiss_hover_tooltip();
        self.code_action_popup
            .open(generation, buffer_id, pane_id, actions);
        self.request_redraw();
    }

    fn execute_code_action_item(&mut self, item: CodeActionItem) {
        if let Some(reason) = &item.disabled_reason {
            self.set_error_flash(format!("Code action disabled: {reason}"), Duration::from_secs(4));
            return;
        }
        let Some(buffer_id) = self.buffers.contains(self.layout.active_buffer_id()).then(|| self.layout.active_buffer_id()).or_else(|| {
            self.buffers.buffer_ids().iter().copied().find(|id| self.buffers.get(*id).and_then(|d| d.path()).and_then(server_kind_for_path).is_some())
        }) else {
            return;
        };
        let kind = self
            .buffers
            .get(buffer_id)
            .and_then(|d| d.path())
            .and_then(server_kind_for_path);
        let Some(kind) = kind else {
            return;
        };
        if item.needs_resolve
            && self.lsp_manager.code_action_resolve_provider(kind)
            && let Some(raw_json) = item.raw_json.clone()
        {
            if let Some(p) = self.pending_resolve_action.take() {
                self.lsp_manager.cancel_request(p.kind, p.request_id);
            }
            let generation = self
                .code_action_resolve_generation
                .fetch_add(1, Ordering::AcqRel)
                + 1;
            if let Some(request_id) = self
                .lsp_manager
                .route_resolve_code_action(kind, raw_json)
            {
                let _ = buffer_id;
                self.pending_resolve_action = Some(PendingResolveActionRequest {
                    kind,
                    request_id,
                    generation,
                });
                self.request_redraw();
                return;
            }
        }
        self.finish_code_action_execution(kind, item);
    }

    fn finish_code_action_execution(&mut self, kind: LspServerKind, item: CodeActionItem) {
        let title = item.title.clone();
        if let Some(edit) = item.edit {
            if let Err(err) = self.apply_workspace_edit_pipeline(
                &edit.edits_by_path,
                &edit.unsupported_ops,
            ) {
                self.set_error_flash(format!("Code action failed: {err}"), Duration::from_secs(5));
                self.request_redraw();
                return;
            }
            if let Some(command) = item.command {
                self.dispatch_execute_code_action_command(kind, command, title);
                return;
            }
            self.set_status_flash(format!("Applied: {title}"), Duration::from_secs(4));
            self.request_redraw();
            return;
        }
        if let Some(command) = item.command {
            self.dispatch_execute_code_action_command(kind, command, title);
        } else if item.needs_resolve {
            self.set_error_flash("Code action requires resolve support", Duration::from_secs(4));
        }
    }

    fn dispatch_execute_code_action_command(
        &mut self,
        kind: LspServerKind,
        command: CommandDto,
        title: String,
    ) {
        if let Some(p) = self.pending_execute_command.take() {
            self.lsp_manager.cancel_request(p.kind, p.request_id);
        }
        let generation = self
            .code_action_resolve_generation
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        let arguments = command.arguments.unwrap_or_default();
        if let Some(request_id) =
            self.lsp_manager
                .route_execute_command(kind, &command.command, arguments)
        {
            self.pending_execute_command = Some(PendingExecuteCommandRequest {
                kind,
                request_id,
                generation,
                title,
            });
            self.request_redraw();
        } else {
            self.set_error_flash("Language server cannot execute command", Duration::from_secs(4));
        }
    }

    fn execute_selected_code_action(&mut self) {
        let Some(item) = self.code_action_popup.selected_item().cloned() else {
            if let Some(reason) = self
                .code_action_popup
                .actions
                .first()
                .and_then(|a| a.disabled_reason.clone())
            {
                self.set_error_flash(format!("Code action disabled: {reason}"), Duration::from_secs(4));
                return;
            }
            self.code_action_popup.close();
            return;
        };
        if let Some(reason) = &item.disabled_reason {
            self.set_error_flash(format!("Code action disabled: {reason}"), Duration::from_secs(4));
            return;
        }
        self.code_action_popup.close();
        self.execute_code_action_item(item);
    }

    fn rename_popup_layout_for(&self) -> Option<RenamePopupLayout> {
        if !self.rename_popup.visible {
            return None;
        }
        let metrics = self.current_layout_metrics();
        let pane_idx = self
            .rename_popup
            .pane_id
            .min(1)
            .min(metrics.pane_count.saturating_sub(1));
        let pane = metrics.panes[pane_idx];
        let doc = self.buffers.get(self.rename_popup.buffer_id?)?;
        let line = self
            .rename_popup
            .target_line
            .min(doc.len_lines().saturating_sub(1));
        let line_str = doc.line_str(line).unwrap_or_default();
        let col_chars = utf16_to_char_col(&line_str, self.rename_popup.target_utf16_col);
        let anchor = self
            .caret_rect_px_for_pane(pane_idx, line, col_chars)
            .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 12.0, 18.0]);
        Some(self.rename_popup.layout(anchor, pane.editor, metrics.scale_factor))
    }

    fn restore_session(&mut self) {
        let root = self.workspace_index.root().to_path_buf();
        match load_session(&root) {
            Ok(Some(state)) => self.apply_session_state(state),
            Ok(None) => {}
            Err(warning) => {
                self.set_status_flash(warning, Duration::from_secs(6));
            }
        }
    }

    fn apply_session_state(&mut self, state: SessionState) {
        let initial_id = self.buffers.buffer_ids().first().copied();
        let SessionState {
            layout: saved_layout,
            sidebar_visible,
            sidebar_width,
            ..
        } = state;
        let mut skipped = 0usize;
        let mut restored_any = false;
        match saved_layout {
            SavedLayout::Single(pane) => {
                let restored =
                    self.restore_saved_pane(pane, 0, &mut skipped, &mut restored_any);
                self.layout = WorkspaceLayoutState::Single(restored);
            }
            SavedLayout::Split {
                axis,
                ratio,
                panes,
                active_pane,
            } => {
                let p0 = self.restore_saved_pane(
                    panes[0].clone(),
                    0,
                    &mut skipped,
                    &mut restored_any,
                );
                let p1 = self.restore_saved_pane(
                    panes[1].clone(),
                    1,
                    &mut skipped,
                    &mut restored_any,
                );
                let mut split = WorkspaceLayoutState::Split {
                    axis,
                    ratio: 0.5,
                    panes: [p0, p1],
                    active_pane: active_pane.min(1),
                };
                split.set_ratio(ratio);
                self.layout = split;
            }
        }
        if !restored_any {
            let fallback_id = initial_id
                .filter(|id| self.buffers.get(*id).is_some_and(|d| d.path().is_none()))
                .unwrap_or_else(|| self.buffers.new_untitled());
            self.layout = WorkspaceLayoutState::Single(PaneState::new(0, fallback_id));
        } else if let Some(fallback_id) = initial_id
            && !self.layout.is_buffer_open_anywhere(fallback_id)
        {
            self.buffers.close_buffer(fallback_id);
        }
        self.config.ui.sidebar_visible = sidebar_visible;
        if let Some(width) = sidebar_width
            && width.is_finite()
        {
            self.config.ui.sidebar_width = width;
        }
        self.apply_config_to_view();
        self.restore_active_pane_view_state();
        self.refresh_git_branch();
        self.update_window_title();
        if skipped > 0 {
            self.set_status_flash(
                format!("Restored session (skipped {skipped} missing file(s))"),
                Duration::from_secs(6),
            );
        }
    }

    fn restore_saved_pane(
        &mut self,
        saved: SavedPane,
        pane_id: usize,
        skipped: &mut usize,
        restored_any: &mut bool,
    ) -> PaneState {
        let saved_active_path = saved.tabs.get(saved.active_tab).cloned();
        let saved_views = saved.views;
        let mut tabs: Vec<BufferId> = Vec::new();
        let mut view_states: HashMap<BufferId, PaneViewState> = HashMap::new();
        for path in saved.tabs {
            match self.buffers.open_or_focus_with_status(&path) {
                Ok((id, _)) => {
                    *restored_any = true;
                    if !tabs.contains(&id) {
                        tabs.push(id);
                    }
                    if let Some(view) = saved_views
                        .iter()
                        .find(|v| normalize_path(&v.path) == normalize_path(&path))
                        && let Some(doc) = self.buffers.get(id)
                    {
                        let clamped = view.clamped_to_document(doc);
                        let cursor = clamped.clamped_char_index(doc);
                        view_states.entry(id).or_insert(PaneViewState {
                            scroll_y: clamped.scroll_y,
                            cursor,
                            selection_anchor: None,
                            ..Default::default()
                        });
                    }
                }
                Err(_) => {
                    *skipped += 1;
                }
            }
        }
        let active_tab = saved_active_path
            .and_then(|ap| {
                tabs.iter().position(|id| {
                    self.buffers
                        .get(*id)
                        .and_then(Document::path)
                        .is_some_and(|p| normalize_path(p) == normalize_path(&ap))
                })
            })
            .unwrap_or(0);
        if tabs.is_empty() {
            let id = self.buffers.new_untitled();
            tabs.push(id);
        }
        let active_tab = active_tab.min(tabs.len().saturating_sub(1));
        PaneState {
            id: pane_id,
            tabs,
            active_tab,
            view_states,
        }
    }

    fn saved_pane_for(&self, pane_idx: usize, pane: &PaneState) -> SavedPane {
        let is_active = pane_idx == self.layout.active_pane_index();
        let active_buf = pane.active_buffer_id();
        let mut tabs: Vec<PathBuf> = Vec::new();
        let mut views: Vec<SavedViewState> = Vec::new();
        let mut active_index = 0usize;
        for &buf_id in &pane.tabs {
            let Some(doc) = self.buffers.get(buf_id) else {
                continue;
            };
            let Some(path) = doc.path() else {
                continue;
            };
            let norm = normalize_path(path);
            let is_active_tab = buf_id == active_buf;
            let view = if is_active && is_active_tab {
                let (line, col) = doc.line_col();
                SavedViewState {
                    path: path.to_path_buf(),
                    line,
                    col,
                    scroll_y: self.get_active_scroll_y(),
                }
            } else {
                let vs = pane.view_states.get(&buf_id).cloned().unwrap_or_default();
                let len = doc.len_chars();
                let cursor = vs.cursor.min(len);
                let rope = doc.rope();
                let line = rope.char_to_line(cursor);
                let col = cursor - rope.line_to_char(line);
                SavedViewState {
                    path: path.to_path_buf(),
                    line,
                    col,
                    scroll_y: vs.scroll_y,
                }
            };
            if let Some(pos) = tabs.iter().position(|p| normalize_path(p) == norm) {
                if is_active_tab {
                    active_index = pos;
                }
                continue;
            }
            if is_active_tab {
                active_index = tabs.len();
            }
            tabs.push(path.to_path_buf());
            views.push(view);
        }
        let active_tab = if tabs.is_empty() {
            0
        } else {
            active_index.min(tabs.len() - 1)
        };
        SavedPane {
            tabs,
            active_tab,
            views,
        }
    }

    fn build_session_state(&self, workspace_root: &Path) -> SessionState {
        let layout = match &self.layout {
            WorkspaceLayoutState::Single(pane) => {
                SavedLayout::Single(self.saved_pane_for(0, pane))
            }
            WorkspaceLayoutState::Split {
                axis,
                ratio,
                panes,
                active_pane,
            } => SavedLayout::Split {
                axis: *axis,
                ratio: *ratio,
                panes: [
                    self.saved_pane_for(0, &panes[0]),
                    self.saved_pane_for(1, &panes[1]),
                ],
                active_pane: *active_pane,
            },
        };
        SessionState::new(
            workspace_root.to_path_buf(),
            layout,
            self.editor_view.sidebar_visible(),
            Some(self.editor_view.sidebar_width_logical()),
        )
    }

    fn save_session_if_enabled(&mut self) {
        if self.session_disabled || !self.config.session.save_on_exit {
            return;
        }
        let root = self.workspace_index.root().to_path_buf();
        if !root.exists() {
            return;
        }
        self.save_active_pane_view_state();
        let state = self.build_session_state(&root);
        if let Err(err) = save_session(&state) {
            eprintln!("lumen: failed to save session: {err}");
        }
    }

    fn open_document_path(&mut self, path: &Path, ensure_top_visible: bool) -> bool {
        let outgoing_id = self.layout.active_buffer_id();
        match self.buffers.open_or_focus_with_status(path) {
            Ok((buf_id, already_open)) => {
                if buf_id != outgoing_id {
                    self.save_active_pane_view_state();
                    let had_tab_in_pane = self.layout.active_pane().tabs.contains(&buf_id);
                    self.layout.active_pane_mut().open_or_focus_tab(buf_id);
                    if had_tab_in_pane {
                        self.restore_active_pane_view_state();
                    } else {
                        self.restore_active_pane_view_state();
                        if ensure_top_visible {
                            let pane_rect = self.active_pane_rect();
                            let total_lines = self.active_doc().len_lines();
                            let next = self.editor_view.ensure_cursor_visible_in_pane(
                                self.get_active_scroll_y(),
                                0,
                                &pane_rect,
                                total_lines,
                            );
                            self.set_active_scroll_y(next);
                        }
                    }
                    if !already_open
                        && let Some(doc) = self.buffers.get(buf_id)
                        && let Some(new_path) = doc.path()
                    {
                        self.lsp_manager.route_did_open(
                            new_path,
                            language_id_for_path(new_path),
                            &doc.text(),
                        );
                    }
                    if !already_open || !self.git_diffs.contains_key(&buf_id) {
                        self.request_git_head_for_buffer(buf_id);
                    }
                }
                self.after_tab_changed();
                true
            }
            Err(err) => {
                eprintln!("lumen: failed to open '{}': {err}", path.display());
                false
            }
        }
    }

    fn execute_command(&mut self, cmd: CommandId) {
        match cmd {
            CommandId::FileSave => {
                self.dismiss_lsp_popups();
                let active_id = self.layout.active_buffer_id();
                let can_format = self.config.editor.format_on_save
                    && self
                        .active_buffer_lsp_context()
                        .is_some_and(|(_, _, kind, _)| {
                            self.lsp_ready_for_kind(kind)
                                && self.lsp_manager.supports_formatting(kind)
                        });
                if can_format && self.dispatch_formatting(true) {
                    return;
                }
                self.save_buffer_with_note(active_id, None);
            }
            CommandId::FileNewTab => {
                self.new_untitled_tab();
                self.focus_target = FocusTarget::Editor;
            }
            CommandId::FileCloseTab => {
                self.close_active_tab();
            }
            CommandId::FileQuickOpen => {
                self.update_palette_rows_limit();
                self.palette
                    .open(PaletteMode::Files, &mut self.workspace_index);
            }
            CommandId::EditUndo => {
                if self.active_doc_mut().undo() {
                    self.sync_after_editor_change(true);
                }
            }
            CommandId::EditRedo => {
                if self.active_doc_mut().redo() {
                    self.sync_after_editor_change(true);
                }
            }
            CommandId::EditSelectAll => {
                self.active_doc_mut().select_all();
            }
            CommandId::EditFindInFile => {
                self.dismiss_lsp_popups();
                self.focus_target = FocusTarget::Editor;
                let buf_id = self.layout.active_buffer_id();
                let active_match = self
                    .buffers
                    .get(buf_id)
                    .and_then(|doc| self.search_overlay.open(doc));
                if let Some(m) = active_match {
                    self.jump_to_match(m);
                }
            }
            CommandId::SearchFindInProject => {
                self.dismiss_lsp_popups();
                self.palette.close();
                self.search_overlay.close();
                let changed = !self.editor_view.sidebar_visible();
                self.config.ui.sidebar_visible = true;
                self.editor_view
                    .set_sidebar(true, self.config.ui.sidebar_width);
                self.sidebar_mode = SidebarMode::Search;
                self.focus_target = FocusTarget::ProjectSearchInput;
                self.clamp_sidebar_scroll();
                self.clamp_all_pane_scrolls();
                if changed {
                    self.persist_config_if_safe();
                }
            }
            CommandId::ViewToggleFileTree => {
                let new_visible = !self.editor_view.sidebar_visible();
                self.config.ui.sidebar_visible = new_visible;
                self.editor_view
                    .set_sidebar(new_visible, self.config.ui.sidebar_width);
                if !new_visible
                    && matches!(
                        self.focus_target,
                        FocusTarget::SidebarFiles
                            | FocusTarget::ProjectSearchInput
                            | FocusTarget::ProjectSearchResults
                    )
                {
                    self.focus_target = FocusTarget::Editor;
                }
                self.clamp_sidebar_scroll();
                self.clamp_all_pane_scrolls();
                self.sync_terminal_pty_size();
                self.persist_config_if_safe();
            }
            CommandId::ViewFocusFileTree => {
                self.palette.close();
                self.search_overlay.close();
                let changed = !self.editor_view.sidebar_visible();
                self.config.ui.sidebar_visible = true;
                self.editor_view
                    .set_sidebar(true, self.config.ui.sidebar_width);
                self.sidebar_mode = SidebarMode::Files;
                self.focus_target = FocusTarget::SidebarFiles;
                self.clamp_sidebar_scroll();
                self.clamp_all_pane_scrolls();
                self.sync_terminal_pty_size();
                if changed {
                    self.persist_config_if_safe();
                }
            }
            CommandId::ViewRefreshFileTree => {
                self.file_tree.refresh();
                self.clamp_file_tree_scroll();
                self.workspace_index.rescan();
            }
            CommandId::ViewToggleLineNumbers => {
                self.editor_view
                    .set_show_line_numbers(!self.editor_view.show_line_numbers());
            }
            CommandId::ViewToggleStatusBar => {
                let saved_scroll = self.get_active_scroll_y();
                let total_lines = self.active_doc().len_lines();
                self.editor_view
                    .set_show_status_bar(!self.editor_view.show_status_bar(), total_lines);
                self.clamp_sidebar_scroll();
                self.clamp_all_pane_scrolls_with_active(saved_scroll);
                self.sync_terminal_pty_size();
            }
            CommandId::ViewZoomIn => {
                let saved_scroll = self.get_active_scroll_y();
                let next_size = (self.editor_view.font_size_logical() + 1.0).clamp(8.0, 48.0);
                let next_lh = (next_size * (26.0 / 18.0)).round().clamp(10.0, 72.0);
                let total_lines = self.active_doc().len_lines();
                self.editor_view
                    .set_font_metrics(next_size, next_lh, total_lines);
                self.clamp_all_pane_scrolls_with_active(saved_scroll);
            }
            CommandId::ViewZoomOut => {
                let saved_scroll = self.get_active_scroll_y();
                let next_size = (self.editor_view.font_size_logical() - 1.0).clamp(8.0, 48.0);
                let next_lh = (next_size * (26.0 / 18.0)).round().clamp(10.0, 72.0);
                let total_lines = self.active_doc().len_lines();
                self.editor_view
                    .set_font_metrics(next_size, next_lh, total_lines);
                self.clamp_all_pane_scrolls_with_active(saved_scroll);
            }
            CommandId::ViewResetFontSize => {
                let saved_scroll = self.get_active_scroll_y();
                let total_lines = self.active_doc().len_lines();
                self.editor_view.set_font_metrics(18.0, 26.0, total_lines);
                self.clamp_all_pane_scrolls_with_active(saved_scroll);
            }
            CommandId::ViewSplitRight => {
                self.split_pane(SplitAxis::Vertical);
            }
            CommandId::ViewSplitDown => {
                self.split_pane(SplitAxis::Horizontal);
            }
            CommandId::ViewFocusOtherPane => {
                let _ = self.focus_other_pane();
            }
            CommandId::ViewCloseSplitPane => {
                let _ = self.close_active_pane();
            }
            CommandId::ViewSwitchSplitOrientation => {
                let _ = self.switch_split_orientation();
            }
            CommandId::LspToggle => {
                self.toggle_lsp();
            }
            CommandId::LspRestart => {
                self.restart_lsp();
            }
            CommandId::LspStopAll => {
                self.stop_all_lsp();
            }
            CommandId::LspGoToDefinition => {
                if let Some(doc) = self.buffers.get(self.layout.active_buffer_id())
                    && let Some(path) = doc.path()
                {
                    let (line, col) = doc.line_col();
                    let path_buf = path.to_path_buf();
                    if let Some(kind) = server_kind_for_path(&path_buf) {
                        let request_id =
                            self.lsp_manager.route_definition(&path_buf, line, col);
                        self.lsp_ui.set_pending_definition_kind(kind, request_id);
                    }
                }
            }
            CommandId::LspTriggerCompletion => {
                self.trigger_completion_manual();
            }
            CommandId::LspShowHover => {
                self.trigger_hover_manual();
            }
            CommandId::LspFindReferences => {
                self.trigger_find_references();
            }
            CommandId::LspRenameSymbol => {
                self.start_rename_symbol();
            }
            CommandId::LspDocumentSymbols => {
                self.open_symbols_palette();
            }
            CommandId::LspCodeActions => {
                self.trigger_code_actions();
            }
            CommandId::LspFormatDocument => {
                self.dispatch_formatting(false);
            }
            CommandId::EditSelectNextOccurrence => {
                self.select_next_occurrence_action();
            }
            CommandId::EditSelectAllOccurrences => {
                self.select_all_occurrences_action();
            }
            CommandId::EditAddCursorAbove => {
                self.add_cursor_vertical_action(-1);
            }
            CommandId::EditAddCursorBelow => {
                self.add_cursor_vertical_action(1);
            }
            CommandId::ConfigToggleFormatOnSave => {
                self.config.editor.format_on_save = !self.config.editor.format_on_save;
                self.persist_config_if_safe();
                let state = if self.config.editor.format_on_save { "on" } else { "off" };
                self.set_status_flash(format!("Format on save: {state}"), Duration::from_secs(3));
            }
            CommandId::NavigateBack => {
                self.navigate_back();
            }
            CommandId::NavigateForward => {
                self.navigate_forward();
            }
            CommandId::NavigateGoToLine => {
                self.open_goto_line_palette();
            }
            CommandId::SessionClear => {
                let root = self.workspace_index.root().to_path_buf();
                match delete_session(&root) {
                    Ok(()) => {
                        self.set_status_flash("Saved session cleared", Duration::from_secs(3));
                    }
                    Err(err) => {
                        self.set_status_flash(
                            format!("Clear session failed: {err}"),
                            Duration::from_secs(5),
                        );
                    }
                }
            }
            CommandId::TerminalToggle => {
                self.toggle_terminal();
            }
            CommandId::TerminalRestart => {
                self.shutdown_terminal();
                self.terminal_exit_code = None;
                self.terminal_selection.clear();
                self.terminal_wakeup_pending.store(false, Ordering::Release);
                self.palette.close();
                self.search_overlay.close();
                self.terminal_visible = true;
                self.editor_view
                    .set_terminal(true, self.config.terminal.height);
                self.clamp_all_pane_scrolls();
                if self.ensure_terminal_spawned() {
                    self.focus_target = FocusTarget::Terminal;
                    self.sync_terminal_pty_size();
                }
            }
            CommandId::TerminalClear => {
                if let Some(ref session) = self.terminal_session {
                    session.clear();
                    self.terminal_selection.clear();
                }
            }
            CommandId::GitRefreshDiff => {
                self.refresh_git_branch();
                for buf_id in self.buffers.buffer_ids().to_vec() {
                    self.request_git_head_for_buffer(buf_id);
                }
            }
            CommandId::GitToggleDiffMarkers => {
                self.config.git.diff_markers = !self.config.git.diff_markers;
                self.persist_config_if_safe();
                if self.config.git.diff_markers {
                    for buf_id in self.buffers.buffer_ids().to_vec() {
                        let is_loaded = self.git_diffs.get(&buf_id).is_some_and(|s| s.loaded);
                        if is_loaded {
                            self.recompute_git_diff_in_memory(buf_id);
                        } else {
                            self.request_git_head_for_buffer(buf_id);
                        }
                    }
                }
            }
            CommandId::GitNextChange => {
                if self.config.git.diff_markers {
                    let active_buf = self.layout.active_buffer_id();
                    let cur_line = self.active_doc().line_col().0;
                    let target = self
                        .git_diffs
                        .get(&active_buf)
                        .and_then(|s| s.markers.next_hunk_line(cur_line));
                    if let Some(target_line) = target {
                        self.record_nav_origin();
                        let total_lines = {
                            let doc = self.active_doc_mut();
                            let clamped = target_line.min(doc.len_lines().saturating_sub(1));
                            doc.set_cursor_line_col(clamped, 0);
                            doc.len_lines()
                        };
                        let pane_rect = self.active_pane_rect();
                        let centered = self.editor_view.center_on_line_in_pane(
                            &pane_rect,
                            target_line,
                            total_lines,
                        );
                        self.set_active_scroll_y(centered);
                        self.update_window_title();
                        self.focus_target = FocusTarget::Editor;
                    }
                }
            }
            CommandId::GitPrevChange => {
                if self.config.git.diff_markers {
                    let active_buf = self.layout.active_buffer_id();
                    let cur_line = self.active_doc().line_col().0;
                    let target = self
                        .git_diffs
                        .get(&active_buf)
                        .and_then(|s| s.markers.prev_hunk_line(cur_line));
                    if let Some(target_line) = target {
                        self.record_nav_origin();
                        let total_lines = {
                            let doc = self.active_doc_mut();
                            let clamped = target_line.min(doc.len_lines().saturating_sub(1));
                            doc.set_cursor_line_col(clamped, 0);
                            doc.len_lines()
                        };
                        let pane_rect = self.active_pane_rect();
                        let centered = self.editor_view.center_on_line_in_pane(
                            &pane_rect,
                            target_line,
                            total_lines,
                        );
                        self.set_active_scroll_y(centered);
                        self.update_window_title();
                        self.focus_target = FocusTarget::Editor;
                    }
                }
            }
            CommandId::ConfigOpen => {
                if let Some(path) = self.effective_config_path() {
                    match lumen_core::ensure_default_config_file(&path) {
                        Ok(_) => {
                            if self.open_document_path(&path, true) {
                                self.focus_target = FocusTarget::Editor;
                            }
                        }
                        Err(err) => {
                            self.set_status_flash(
                                format!("Config open failed: {err}"),
                                Duration::from_secs(5),
                            );
                        }
                    }
                }
            }
            CommandId::ConfigReload => {
                self.reload_and_apply_config();
            }
            CommandId::AppQuit => {
                self.quit_requested = true;
            }
        }
    }

    fn handle_keyboard(&mut self, event: &winit::event::KeyEvent) -> bool {
        self.handle_key_input_with_physical(
            event.state,
            &event.logical_key,
            Some(event.physical_key),
            event.text.as_deref(),
        )
    }

    #[cfg(test)]
    fn handle_key_input(
        &mut self,
        state: ElementState,
        logical_key: &Key,
        text: Option<&str>,
    ) -> bool {
        self.handle_key_input_with_physical(state, logical_key, None, text)
    }

    fn handle_key_input_with_physical(
        &mut self,
        state: ElementState,
        logical_key: &Key,
        physical_key: Option<PhysicalKey>,
        text: Option<&str>,
    ) -> bool {
        if state != ElementState::Pressed {
            return false;
        }
        self.expire_status_flash();

        // 0a. Reserved Ctrl+` toggle works globally (including from Terminal focus).
        if is_terminal_toggle_shortcut(logical_key, physical_key, self.modifiers) {
            self.toggle_terminal();
            return true;
        }

        // 0b. Reserved Ctrl+Shift+P Command Palette toggle works globally (including from Terminal focus).
        if self.modifiers.control_key()
            && self.modifiers.shift_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && let Key::Character(ch) = logical_key
            && ch.eq_ignore_ascii_case("p")
        {
            self.dismiss_lsp_popups();
            self.update_palette_rows_limit();
            self.palette
                .toggle_mode(PaletteMode::Commands, &mut self.workspace_index);
            return true;
        }

        // 0c. Terminal focus isolation (evaluated BEFORE global editor shortcuts).
        if self.effective_focus() == FocusTarget::Terminal {
            if self.modifiers.control_key()
                && self.modifiers.shift_key()
                && !self.modifiers.alt_key()
                && !self.modifiers.super_key()
                && let Key::Character(ch) = logical_key
            {
                if ch.eq_ignore_ascii_case("c") {
                    if let Some(range) = self.terminal_selection.normalized_range()
                        && let Some(ref session) = self.terminal_session
                    {
                        let snap = session.snapshot_visible_rows();
                        let selected = TerminalSelection::extract_selected_text(&snap, range);
                        if !selected.is_empty() {
                            self.clipboard_set_text(&selected);
                        }
                    }
                    return true;
                }
                if ch.eq_ignore_ascii_case("v") {
                    if let Some(pasted) = self.clipboard_get_text()
                        && let Some(ref session) = self.terminal_session
                    {
                        let mode = session.input_modes();
                        let bytes = lumen_term::encode_paste(&pasted, mode.bracketed_paste);
                        let _ = session.write_bytes(&bytes);
                        session.reset_scrollback();
                        self.terminal_selection.clear();
                    }
                    return true;
                }
            }

            if let Some(ref session) = self.terminal_session {
                let mode = session.input_modes();
                if let Some(bytes) = winit_key_to_term_bytes(
                    logical_key,
                    physical_key,
                    text,
                    self.modifiers,
                    mode,
                ) {
                    let _ = session.write_bytes(&bytes);
                    session.reset_scrollback();
                    self.terminal_selection.clear();
                    return true;
                }
            }
            return false;
        }

        // 0c2. Esc dismisses active LSP popups/tooltips and collapses multi-cursors.
        if !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && matches!(logical_key, Key::Named(NamedKey::Escape))
            && self.focus_target == FocusTarget::Editor
            && !self.palette.is_open()
            && !self.search_overlay.is_open()
        {
            if self.rename_popup.is_visible() {
                self.cancel_pending_rename_requests();
                self.rename_generation.fetch_add(1, Ordering::AcqRel);
                self.rename_popup.close();
                self.request_redraw();
                return true;
            } else if self.code_action_popup.is_visible() {
                self.code_action_popup.close();
                self.request_redraw();
                return true;
            } else if self.completion_popup.is_visible() {
                self.dismiss_completion_popup();
                self.request_redraw();
                return true;
            } else if self.hover_tooltip.is_visible() {
                self.dismiss_hover_tooltip();
                self.request_redraw();
                return true;
            } else if self.collapse_cursors_action() {
                return true;
            }
        }

        // 0c3. Alt+Left / Alt+Right navigate history in editor focus (terminal focus
        // already returned above, so terminal Alt+Left/Right passes through to the PTY).
        if self.modifiers.alt_key()
            && !self.modifiers.control_key()
            && !self.modifiers.super_key()
            && self.effective_focus() == FocusTarget::Editor
        {
            match logical_key {
                Key::Named(NamedKey::ArrowLeft) => {
                    self.navigate_back();
                    return true;
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.navigate_forward();
                    return true;
                }
                _ => {}
            }
        }

        // 0c4. Ctrl+Alt+Up/Down add a cursor vertically (editor focus only).
        if self.modifiers.control_key()
            && self.modifiers.alt_key()
            && !self.modifiers.shift_key()
            && !self.modifiers.super_key()
            && self.effective_focus() == FocusTarget::Editor
        {
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    self.add_cursor_vertical_action(-1);
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.add_cursor_vertical_action(1);
                    return true;
                }
                _ => {}
            }
        }

        // 0d. Ctrl+Alt+W: Close active split pane (evaluated before !alt guards).
        if self.modifiers.control_key()
            && self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && !self.modifiers.shift_key()
            && let Key::Character(ch) = logical_key
            && ch.eq_ignore_ascii_case("w")
        {
            return self.close_active_pane();
        }

        // 1. Global Ctrl shortcuts (!Alt && !Super).
        if self.modifiers.control_key() && !self.modifiers.alt_key() && !self.modifiers.super_key()
        {
            if !self.modifiers.shift_key()
                && (matches!(logical_key, Key::Named(NamedKey::Space))
                    || matches!(logical_key, Key::Character(c) if c.as_str() == " "))
            {
                self.execute_command(CommandId::LspTriggerCompletion);
                return true;
            }
            let is_backslash = physical_key == Some(PhysicalKey::Code(KeyCode::Backslash))
                || matches!(logical_key, Key::Character(c) if c.as_str() == "\\" || c.as_str() == "|");
            if is_backslash {
                if self.modifiers.shift_key() {
                    self.execute_command(CommandId::ViewSplitDown);
                } else {
                    self.execute_command(CommandId::ViewSplitRight);
                }
                return true;
            }

            if let Key::Character(ch) = logical_key {
                if self.modifiers.shift_key() && ch.eq_ignore_ascii_case("p") {
                    self.update_palette_rows_limit();
                    self.palette
                        .toggle_mode(PaletteMode::Commands, &mut self.workspace_index);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("p") {
                    self.dismiss_lsp_popups();
                    self.update_palette_rows_limit();
                    self.palette
                        .toggle_mode(PaletteMode::Files, &mut self.workspace_index);
                    return true;
                }
                if self.modifiers.shift_key() && ch.eq_ignore_ascii_case("f") {
                    self.execute_command(CommandId::SearchFindInProject);
                    return true;
                }
                if self.modifiers.shift_key() && ch.eq_ignore_ascii_case("l") {
                    self.execute_command(CommandId::LspToggle);
                    return true;
                }
                if self.modifiers.shift_key() && ch.eq_ignore_ascii_case("e") {
                    self.execute_command(CommandId::ViewFocusFileTree);
                    return true;
                }
                if self.modifiers.shift_key() && ch.eq_ignore_ascii_case("o") {
                    self.execute_command(CommandId::LspDocumentSymbols);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("g") {
                    self.execute_command(CommandId::NavigateGoToLine);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("k") {
                    self.execute_command(CommandId::LspShowHover);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("b") {
                    self.execute_command(CommandId::ViewToggleFileTree);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.as_str() == "1" {
                    return self.focus_pane(0);
                }
                if !self.modifiers.shift_key() && ch.as_str() == "2" {
                    return self.focus_pane(1);
                }
                if ch.as_str() == "=" || ch.as_str() == "+" {
                    self.execute_command(CommandId::ViewZoomIn);
                    return true;
                }
                if ch.as_str() == "-" {
                    self.execute_command(CommandId::ViewZoomOut);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.as_str() == "0" {
                    self.execute_command(CommandId::ViewResetFontSize);
                    return true;
                }
                if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("q") {
                    self.execute_command(CommandId::AppQuit);
                    return true;
                }
            }
        }

        // 2. Unified Palette modal focus precedence.
        if self.palette.is_open() {
            if self.modifiers.control_key()
                && !self.modifiers.shift_key()
                && !self.modifiers.alt_key()
                && !self.modifiers.super_key()
                && let Key::Character(ch) = logical_key
                && ch.eq_ignore_ascii_case("v")
                && let Some(pasted) = self.clipboard_get_text()
            {
                let single_line: String =
                    pasted.chars().filter(|&c| c != '\r' && c != '\n').collect();
                if !single_line.is_empty() {
                    let prev_mode = self.palette.mode();
                    let action = self
                        .palette
                        .handle_text(&single_line, &mut self.workspace_index);
                    let result = !matches!(action, PaletteAction::None);
                    if !matches!(action, PaletteAction::Closed) {
                        self.sync_palette_aux_state(prev_mode);
                    }
                    return result;
                }
                return false;
            }
            if self.modifiers.control_key()
                || self.modifiers.alt_key()
                || self.modifiers.super_key()
            {
                return false;
            }

            let prev_mode = self.palette.mode();
            let action = match logical_key {
                Key::Named(NamedKey::Escape) => self.palette.handle_escape(),
                Key::Named(NamedKey::ArrowUp) => self.palette.handle_move_up(),
                Key::Named(NamedKey::ArrowDown) => self.palette.handle_move_down(),
                Key::Named(NamedKey::Enter) => self.palette.handle_enter(),
                Key::Named(NamedKey::Backspace) => {
                    self.palette.handle_backspace(&mut self.workspace_index)
                }
                _ => {
                    if let Some(t) = text {
                        self.palette.handle_text(t, &mut self.workspace_index)
                    } else {
                        PaletteAction::None
                    }
                }
            };

            return match action {
                PaletteAction::GoToLine { line, col } => {
                    self.commit_goto_line(line, col);
                    true
                }
                PaletteAction::OpenSymbol { line, col_utf16 } => {
                    self.palette_symbols_buffer = None;
                    self.open_symbol_from_palette(line, col_utf16);
                    true
                }
                PaletteAction::OpenFile(path) => {
                    self.record_nav_origin();
                    self.open_document_path(&path, true);
                    self.focus_target = FocusTarget::Editor;
                    true
                }
                PaletteAction::ExecuteCommand(cmd) => {
                    self.execute_command(cmd);
                    true
                }
                PaletteAction::None => {
                    self.sync_palette_aux_state(prev_mode);
                    false
                }
                PaletteAction::Redraw | PaletteAction::Closed => {
                    self.sync_palette_aux_state(prev_mode);
                    true
                }
            };
        }

        // 3. Global Tab & File shortcuts (Ctrl held, !Alt && !Super).
        if self.modifiers.control_key() && !self.modifiers.alt_key() && !self.modifiers.super_key()
        {
            if matches!(logical_key, Key::Named(NamedKey::Tab)) {
                if self.modifiers.shift_key() {
                    self.prev_tab();
                } else {
                    self.next_tab();
                }
                return true;
            }

            if !self.modifiers.shift_key()
                && let Key::Character(ch) = logical_key
            {
                if ch.eq_ignore_ascii_case("n") {
                    self.execute_command(CommandId::FileNewTab);
                    return true;
                }
                if ch.eq_ignore_ascii_case("w") {
                    self.execute_command(CommandId::FileCloseTab);
                    return true;
                }
                if ch.eq_ignore_ascii_case("s") {
                    self.execute_command(CommandId::FileSave);
                    return true;
                }
                if ch.eq_ignore_ascii_case("f") {
                    self.execute_command(CommandId::EditFindInFile);
                    return true;
                }
            }
        }

        // 4. Search Overlay focus precedence (!palette.is_open()).
        if self.search_overlay.is_open() {
            if self.modifiers.control_key()
                && !self.modifiers.shift_key()
                && !self.modifiers.alt_key()
                && !self.modifiers.super_key()
                && let Key::Character(ch) = logical_key
                && ch.eq_ignore_ascii_case("v")
                && let Some(pasted) = self.clipboard_get_text()
            {
                let single_line: String =
                    pasted.chars().filter(|&c| c != '\r' && c != '\n').collect();
                if !single_line.is_empty() {
                    let active_buf = self.layout.active_buffer_id();
                    let action = self
                        .buffers
                        .get(active_buf)
                        .map_or(SearchOverlayAction::None, |doc| {
                            self.search_overlay.handle_text(&single_line, doc)
                        });
                    return match action {
                        SearchOverlayAction::None => false,
                        SearchOverlayAction::Redraw | SearchOverlayAction::Closed => true,
                        SearchOverlayAction::JumpTo(m) => {
                            self.jump_to_match(m);
                            true
                        }
                    };
                }
                return false;
            }
            if self.modifiers.control_key()
                || self.modifiers.alt_key()
                || self.modifiers.super_key()
            {
                return false;
            }

            let active_buf = self.layout.active_buffer_id();
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.search_overlay.handle_escape();
                    return true;
                }
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::F3) => {
                    let next = if self.modifiers.shift_key() {
                        self.search_overlay.prev_match()
                    } else {
                        self.search_overlay.next_match()
                    };
                    if let Some(m) = next {
                        self.jump_to_match(m);
                    }
                    return true;
                }
                Key::Named(NamedKey::Backspace) => {
                    let action = self
                        .buffers
                        .get(active_buf)
                        .map_or(SearchOverlayAction::None, |doc| {
                            self.search_overlay.handle_backspace(doc)
                        });
                    return match action {
                        SearchOverlayAction::None => false,
                        SearchOverlayAction::Redraw | SearchOverlayAction::Closed => true,
                        SearchOverlayAction::JumpTo(m) => {
                            self.jump_to_match(m);
                            true
                        }
                    };
                }
                _ => {
                    if let Some(t) = text {
                        let action = self
                            .buffers
                            .get(active_buf)
                            .map_or(SearchOverlayAction::None, |doc| {
                                self.search_overlay.handle_text(t, doc)
                            });
                        return match action {
                            SearchOverlayAction::None => false,
                            SearchOverlayAction::Redraw | SearchOverlayAction::Closed => true,
                            SearchOverlayAction::JumpTo(m) => {
                                self.jump_to_match(m);
                                true
                            }
                        };
                    }
                    return false;
                }
            }
        }

        // 5. Sidebar Files focus isolation (never falls through to Editor editing).
        if self.focus_target == FocusTarget::SidebarFiles {
            if self.modifiers.control_key()
                || self.modifiers.alt_key()
                || self.modifiers.super_key()
            {
                return false;
            }
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    if self.file_tree.move_up() {
                        let vis = self.sidebar_visible_rows();
                        self.file_tree.ensure_selected_visible(vis);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if self.file_tree.move_down() {
                        let vis = self.sidebar_visible_rows();
                        self.file_tree.ensure_selected_visible(vis);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::ArrowRight) => {
                    let idx = self.file_tree.selected_index();
                    if let Some(row) = self.file_tree.rows().get(idx).cloned() {
                        if row.is_dir {
                            if !self.file_tree.expand(idx) {
                                self.file_tree.move_down();
                            }
                            let vis = self.sidebar_visible_rows();
                            self.file_tree.ensure_selected_visible(vis);
                            return true;
                        } else {
                            self.open_document_path(&row.path, true);
                            self.focus_target = FocusTarget::Editor;
                            return true;
                        }
                    }
                    return false;
                }
                Key::Named(NamedKey::Enter) => {
                    let idx = self.file_tree.selected_index();
                    if let Some(row) = self.file_tree.rows().get(idx).cloned() {
                        if row.is_dir {
                            self.file_tree.toggle_expand(idx);
                            let vis = self.sidebar_visible_rows();
                            self.file_tree.ensure_selected_visible(vis);
                            return true;
                        } else {
                            self.open_document_path(&row.path, true);
                            self.focus_target = FocusTarget::Editor;
                            return true;
                        }
                    }
                    return false;
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    let idx = self.file_tree.selected_index();
                    if self.file_tree.collapse_or_parent(idx) {
                        let vis = self.sidebar_visible_rows();
                        self.file_tree.ensure_selected_visible(vis);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::Escape) => {
                    self.focus_target = FocusTarget::Editor;
                    return true;
                }
                _ => return false,
            }
        }

        // 6. Project Search Input focus isolation.
        if self.focus_target == FocusTarget::ProjectSearchInput {
            if !self.modifiers.control_key()
                && self.modifiers.alt_key()
                && !self.modifiers.super_key()
                && let Key::Character(ch) = logical_key
            {
                if ch.eq_ignore_ascii_case("c") {
                    match self.project_search.toggle_case_sensitive() {
                        ProjectSearchAction::TriggerSearch => self.trigger_project_search(),
                        ProjectSearchAction::Redraw => {}
                        _ => return false,
                    }
                    return true;
                }
                if ch.eq_ignore_ascii_case("r") {
                    match self.project_search.toggle_regex() {
                        ProjectSearchAction::TriggerSearch => self.trigger_project_search(),
                        ProjectSearchAction::Redraw => {}
                        _ => return false,
                    }
                    return true;
                }
            }

            if self.modifiers.control_key()
                && !self.modifiers.shift_key()
                && !self.modifiers.alt_key()
                && !self.modifiers.super_key()
                && let Key::Character(ch) = logical_key
            {
                if ch.eq_ignore_ascii_case("v") {
                    if let Some(pasted) = self.clipboard_get_text() {
                        let single_line: String =
                            pasted.chars().filter(|&c| c != '\r' && c != '\n').collect();
                        if !single_line.is_empty()
                            && self.project_search.handle_text(&single_line)
                                == ProjectSearchAction::TriggerSearch
                        {
                            self.trigger_project_search();
                            return true;
                        }
                    }
                    return false;
                }
                if ch.eq_ignore_ascii_case("c") {
                    let query = self.project_search.query().to_string();
                    if !query.is_empty() {
                        self.clipboard_set_text(&query);
                    }
                    return false;
                }
                if ch.eq_ignore_ascii_case("x") {
                    let query = self.project_search.query().to_string();
                    if !query.is_empty() {
                        self.clipboard_set_text(&query);
                    }
                    if self.project_search.clear_query() == ProjectSearchAction::TriggerSearch {
                        self.trigger_project_search();
                        return true;
                    }
                    return false;
                }
            }

            if self.modifiers.control_key()
                || self.modifiers.alt_key()
                || self.modifiers.super_key()
            {
                return false;
            }

            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.focus_target = FocusTarget::Editor;
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) | Key::Named(NamedKey::Enter) => {
                    if !self.project_search.rows().is_empty() {
                        self.focus_target = FocusTarget::ProjectSearchResults;
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::Backspace) => {
                    if self.project_search.handle_backspace() == ProjectSearchAction::TriggerSearch
                    {
                        self.trigger_project_search();
                        return true;
                    }
                    return false;
                }
                _ => {
                    if let Some(t) = text
                        && self.project_search.handle_text(t) == ProjectSearchAction::TriggerSearch
                    {
                        self.trigger_project_search();
                        return true;
                    }
                    return false;
                }
            }
        }

        // 7. Project Search Results focus isolation.
        if self.focus_target == FocusTarget::ProjectSearchResults {
            if self.sidebar_mode == SidebarMode::Refs {
                if self.modifiers.control_key()
                    || self.modifiers.alt_key()
                    || self.modifiers.super_key()
                {
                    return false;
                }
                match logical_key {
                    Key::Named(NamedKey::ArrowUp) => {
                        let vis = self.refs_visible_rows();
                        self.clamp_refs_scroll();
                        return matches!(self.refs.move_up(vis), ProjectSearchAction::Redraw);
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        let vis = self.refs_visible_rows();
                        self.clamp_refs_scroll();
                        return matches!(self.refs.move_down(vis), ProjectSearchAction::Redraw);
                    }
                    Key::Named(NamedKey::Enter) => {
                        if let ProjectSearchAction::OpenHit {
                            path,
                            line,
                            col_start,
                            col_end,
                        } = self.refs.activate_selected()
                        {
                            self.jump_to_project_hit(&path, line, col_start, col_end);
                            return true;
                        }
                        return false;
                    }
                    Key::Named(NamedKey::Escape) => {
                        self.focus_target = FocusTarget::Editor;
                        return true;
                    }
                    _ => return false,
                }
            }
            if self.modifiers.control_key()
                || self.modifiers.alt_key()
                || self.modifiers.super_key()
            {
                return false;
            }

            match logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    let vis = self.project_search_visible_rows();
                    return matches!(
                        self.project_search.move_up(vis),
                        ProjectSearchAction::Redraw
                    );
                }
                Key::Named(NamedKey::ArrowDown) => {
                    let vis = self.project_search_visible_rows();
                    return matches!(
                        self.project_search.move_down(vis),
                        ProjectSearchAction::Redraw
                    );
                }
                Key::Named(NamedKey::Enter) => {
                    if let ProjectSearchAction::OpenHit {
                        path,
                        line,
                        col_start,
                        col_end,
                    } = self.project_search.activate_selected()
                    {
                        self.jump_to_project_hit(&path, line, col_start, col_end);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::Escape) => {
                    self.focus_target = FocusTarget::ProjectSearchInput;
                    return true;
                }
                _ => return false,
            }
        }

        // 7a. Inline rename popup key routing.
        if self.rename_popup.is_visible()
            && self.focus_target == FocusTarget::Editor
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            if self.modifiers.control_key() {
                if let Key::Character(ch) = logical_key {
                    if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("a") {
                        self.rename_popup.select_all();
                        self.request_redraw();
                        return true;
                    }
                    if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("c") {
                        if let Some(text) = self.rename_popup.copy_text() {
                            self.clipboard_set_text(&text);
                        }
                        return true;
                    }
                    if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("x") {
                        if let Some(text) = self.rename_popup.cut_text() {
                            self.clipboard_set_text(&text);
                        }
                        self.request_redraw();
                        return true;
                    }
                    if !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("v") {
                        if let Some(pasted) = self.clipboard_get_text() {
                            self.rename_popup.paste_text(&pasted);
                        }
                        self.request_redraw();
                        return true;
                    }
                }
                return false;
            }
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.cancel_pending_rename_requests();
                    self.rename_generation.fetch_add(1, Ordering::AcqRel);
                    self.rename_popup.close();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::Enter) => {
                    self.dispatch_rename();
                    return true;
                }
                Key::Named(NamedKey::Backspace) => {
                    self.rename_popup.backspace();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::Delete) => {
                    self.rename_popup.delete();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    self.rename_popup.move_left();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.rename_popup.move_right();
                    self.request_redraw();
                    return true;
                }
                _ => {
                    if let Some(t) = text {
                        self.rename_popup.insert_str(t);
                        self.request_redraw();
                        return true;
                    }
                    if let Key::Character(ch) = logical_key {
                        self.rename_popup.insert_str(ch.as_str());
                        self.request_redraw();
                        return true;
                    }
                    return false;
                }
            }
        }

        // 7a2. Code Actions popup key routing.
        if self.code_action_popup.is_visible()
            && self.code_action_popup.buffer_id == Some(self.layout.active_buffer_id())
            && self.effective_focus() == FocusTarget::Editor
            && !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    self.code_action_popup.move_up();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.code_action_popup.move_down();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::Enter) => {
                    self.execute_selected_code_action();
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::Escape) => {
                    self.code_action_popup.close();
                    self.request_redraw();
                    return true;
                }
                _ => {}
            }
        }

        // 7b. Autocomplete popup key routing.
        if self.completion_popup.is_visible()
            && self.effective_focus() == FocusTarget::Editor
            && !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    self.completion_popup.move_up();
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.completion_popup.move_down();
                    return true;
                }
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Tab) => {
                    if let Some(item) = self.completion_popup.selected_item().cloned() {
                        self.accept_completion_item(item);
                    } else {
                        self.dismiss_completion_popup();
                    }
                    return true;
                }
                Key::Named(NamedKey::Escape) => {
                    self.dismiss_completion_popup();
                    return true;
                }
                _ => {}
            }
        }

        // 8. Editor shortcuts & text input.
        if self.modifiers.control_key() && !self.modifiers.alt_key() && !self.modifiers.super_key()
        {
            if let Key::Character(ch) = logical_key {
                if self.modifiers.shift_key() && ch.eq_ignore_ascii_case("z")
                    || !self.modifiers.shift_key() && ch.eq_ignore_ascii_case("y")
                {
                    if self.active_doc_mut().redo() {
                        self.sync_after_editor_change(true);
                        return true;
                    }
                    return false;
                }
                if !self.modifiers.shift_key() {
                    if ch.eq_ignore_ascii_case("z") {
                        if self.active_doc_mut().undo() {
                            self.sync_after_editor_change(true);
                            return true;
                        }
                        return false;
                    }
                    if ch.eq_ignore_ascii_case("a") {
                        self.active_doc_mut().select_all();
                        return true;
                    }
                    if ch.eq_ignore_ascii_case("d") {
                        self.execute_command(CommandId::EditSelectNextOccurrence);
                        return true;
                    }
                    if ch.as_str() == "." {
                        self.execute_command(CommandId::LspCodeActions);
                        return true;
                    }
                    if ch.eq_ignore_ascii_case("c") {
                        if let Some(sel) = self.active_doc().selected_text() {
                            self.clipboard_set_text(&sel);
                        }
                        return false;
                    }
                    if ch.eq_ignore_ascii_case("x") {
                        if let Some(sel) = self.active_doc_mut().cut_selection() {
                            self.clipboard_set_text(&sel);
                            self.sync_after_editor_change(true);
                            return true;
                        }
                        return false;
                    }
                    if ch.eq_ignore_ascii_case("v") {
                        if let Some(pasted) = self.clipboard_get_text() {
                            self.active_doc_mut().paste_str(&pasted);
                            self.sync_after_editor_change(true);
                            return true;
                        }
                        return false;
                    }
                }
            }
            return false;
        }

        // Shift+Alt+F: Format Document.
        if !self.modifiers.control_key()
            && self.modifiers.alt_key()
            && self.modifiers.shift_key()
            && !self.modifiers.super_key()
            && self.focus_target == FocusTarget::Editor
            && let Key::Character(ch) = logical_key
            && ch.eq_ignore_ascii_case("f")
        {
            self.execute_command(CommandId::LspFormatDocument);
            return true;
        }

        // F2: Rename symbol.
        if !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && matches!(logical_key, Key::Named(NamedKey::F2))
        {
            self.execute_command(CommandId::LspRenameSymbol);
            return true;
        }

        // F12 / Shift+F12: Go-to-Definition / Find References.
        if !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && matches!(logical_key, Key::Named(NamedKey::F12))
        {
            if self.modifiers.shift_key() {
                self.execute_command(CommandId::LspFindReferences);
            } else {
                self.execute_command(CommandId::LspGoToDefinition);
            }
            return false;
        }

        // Ignore character/editing shortcuts when Ctrl, Alt, or Super is held.
        if self.modifiers.control_key() || self.modifiers.alt_key() || self.modifiers.super_key() {
            return false;
        }

        let extend = self.modifiers.shift_key();
        let insert_spaces = self.config.editor.insert_spaces;
        let tab_size = self.config.editor.tab_size.clamp(1, 16);
        let mut typed_char: Option<char> = None;
        let (redraw_needed, text_mutated) = {
            let doc = self.active_doc_mut();
            match logical_key {
                Key::Named(NamedKey::Enter) => {
                    doc.insert_str("\n");
                    (true, true)
                }
                Key::Named(NamedKey::Tab) => {
                    if insert_spaces {
                        let spaces = " ".repeat(tab_size);
                        doc.insert_str(&spaces);
                    } else {
                        doc.insert_str("\t");
                    }
                    (true, true)
                }
                Key::Named(NamedKey::Backspace) => {
                    let changed = doc.has_selection() || doc.cursor_char() > 0;
                    doc.backspace();
                    (true, changed)
                }
                Key::Named(NamedKey::Delete) => {
                    let changed = doc.has_selection() || doc.cursor_char() < doc.len_chars();
                    doc.delete();
                    (true, changed)
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    doc.move_left_with_selection(extend);
                    (true, false)
                }
                Key::Named(NamedKey::ArrowRight) => {
                    doc.move_right_with_selection(extend);
                    (true, false)
                }
                Key::Named(NamedKey::ArrowUp) => {
                    doc.move_up_with_selection(extend);
                    (true, false)
                }
                Key::Named(NamedKey::ArrowDown) => {
                    doc.move_down_with_selection(extend);
                    (true, false)
                }
                Key::Named(NamedKey::Home) => {
                    doc.move_home_with_selection(extend);
                    (true, false)
                }
                Key::Named(NamedKey::End) => {
                    doc.move_end_with_selection(extend);
                    (true, false)
                }
                _ => {
                    if let Some(t) = text {
                        let filtered: String =
                            t.chars().filter(|&c| c >= ' ' && c != '\x7f').collect();
                        if !filtered.is_empty() {
                            typed_char = filtered.chars().last();
                            doc.insert_str(&filtered);
                            (true, true)
                        } else {
                            (false, false)
                        }
                    } else {
                        (false, false)
                    }
                }
            }
        };

        if redraw_needed {
            self.sync_after_editor_change(text_mutated);
            if text_mutated {
                self.handle_completion_after_edit(typed_char);
            } else {
                self.handle_cursor_move_after_edit();
            }
        }
        redraw_needed
    }

    fn handle_cursor_moved(&mut self, x: f64, y: f64) -> bool {
        self.cursor_pos_px = Some((x, y));
        if self.sidebar_resizing {
            let scale = self.editor_view.scale_factor_f32().max(0.1);
            let new_width_logical = (x as f32 / scale).clamp(160.0, 480.0);
            self.config.ui.sidebar_width = new_width_logical;
            self.editor_view.set_sidebar(true, new_width_logical);
            self.clamp_sidebar_scroll();
            self.clamp_all_pane_scrolls();
            self.sync_terminal_pty_size();
            return true;
        }
        if self.terminal_resizing {
            let metrics = self.current_layout_metrics();
            if let Some(new_h) = metrics.terminal_height_from_cursor(y as f32) {
                self.config.terminal.height = new_h;
                self.editor_view.set_terminal(true, new_h);
                self.clamp_all_pane_scrolls();
                self.sync_terminal_pty_size();
                return true;
            }
            return false;
        }
        if self.terminal_selecting && self.terminal_visible && !self.palette.is_open() {
            let grid = self.current_terminal_grid_metrics();
            let [bx, by, bw, bh] = grid.body_rect_px;
            if bw > 0.0 && bh > 0.0 {
                let cx = (x as f32).clamp(bx, bx + bw - 0.01);
                let cy = (y as f32).clamp(by, by + bh - 0.01);
                if let Some((row, col)) = grid.pixel_to_cell_clamped(cx, cy) {
                    let prev = self.terminal_selection.cursor();
                    self.terminal_selection.update(row, col);
                    return prev != Some((row, col));
                }
            }
            return false;
        }
        if self.split_dragging {
            let metrics = self.current_layout_metrics();
            if let Some(new_ratio) = metrics.split_ratio_from_cursor(x as f32, y as f32) {
                self.layout.set_ratio(new_ratio);
                let updated = self.current_layout_metrics();
                let divider_pos_px = updated.split_divider.map(|d| match d.axis {
                    SplitAxis::Vertical => d.line_rect_px[0].round() as i32,
                    SplitAxis::Horizontal => d.line_rect_px[1].round() as i32,
                });
                if divider_pos_px != self.last_divider_pos_px {
                    self.last_divider_pos_px = divider_pos_px;
                    self.clamp_all_pane_scrolls();
                    return true;
                }
            }
            return false;
        }
        if self.mouse_dragging && !self.palette.is_open() {
            let pane_rect = self.active_pane_rect();
            let scroll_y = self.get_active_scroll_y();
            let new_char = self.editor_view.pixel_to_char_index_in_pane(
                &pane_rect,
                scroll_y,
                self.active_doc(),
                x,
                y,
            );
            if new_char != self.active_doc().cursor_char() {
                self.active_doc_mut().set_cursor_char(new_char, true);
                return true;
            }
            return false;
        }
        if self.sidebar_resizing || self.terminal_resizing || self.split_dragging || self.terminal_selecting {
            return false;
        }
        self.update_hover_target_for_cursor(x, y)
    }

    fn handle_left_mouse_press(&mut self) -> bool {
        let Some((x, y)) = self.cursor_pos_px else {
            return false;
        };
        let metrics = self.current_layout_metrics();

        if self.completion_popup.is_visible()
            && let Some(layout) = self.completion_popup_layout_for()
            && let Some(row) = self.completion_popup.hit_test_row(&layout, x as f32, y as f32)
        {
            if let Some(item) = self.completion_popup.select_visible_row(row).cloned() {
                self.accept_completion_item(item);
            }
            return true;
        }
        if self.completion_popup.is_visible() {
            self.dismiss_completion_popup();
        }
        if self.hover_tooltip.is_visible() {
            let inside = self
                .hover_tooltip_layout_for()
                .is_some_and(|l| self.hover_tooltip.contains_px(&l, x as f32, y as f32));
            if !inside {
                self.dismiss_hover_tooltip();
            }
        }
        if self.rename_popup.is_visible() {
            let inside = self.rename_popup_layout_for().is_some_and(|l| {
                let [rx, ry, rw, rh] = l.border_rect_px;
                (x as f32) >= rx
                    && (x as f32) < rx + rw
                    && (y as f32) >= ry
                    && (y as f32) < ry + rh
            });
            if inside {
                return true;
            }
            self.cancel_pending_rename_requests();
            self.rename_generation.fetch_add(1, Ordering::AcqRel);
            self.rename_popup.close();
            self.request_redraw();
        }
        if self.code_action_popup.is_visible() {
            if let Some(layout) = self.code_action_popup_layout_for()
                && let Some(row) =
                    self.code_action_popup
                        .hit_test_row(&layout, x as f32, y as f32)
            {
                let item = self
                    .code_action_popup
                    .select_visible_row(row)
                    .cloned();
                if let Some(item) = item {
                    if let Some(reason) = &item.disabled_reason {
                        self.set_error_flash(
                            format!("Code action disabled: {reason}"),
                            Duration::from_secs(4),
                        );
                    } else {
                        self.code_action_popup.close();
                        self.execute_code_action_item(item);
                    }
                }
                return true;
            }
            self.code_action_popup.close();
            self.request_redraw();
        }

        // 1. Sidebar resize handle drag.
        if !self.palette.is_open() && metrics.contains_sidebar_resize_handle(x as f32, y as f32) {
            self.sidebar_resizing = true;
            self.terminal_resizing = false;
            self.terminal_selecting = false;
            self.split_dragging = false;
            self.mouse_dragging = false;
            return false;
        }

        // 1b. Terminal resize handle drag (checked BEFORE terminal body).
        if !self.palette.is_open() && metrics.contains_terminal_resize_handle(x as f32, y as f32) {
            self.terminal_resizing = true;
            self.sidebar_resizing = false;
            self.terminal_selecting = false;
            self.split_dragging = false;
            self.mouse_dragging = false;
            return true;
        }

        // 2. Split divider drag.
        if !self.palette.is_open() && metrics.contains_split_divider(x as f32, y as f32) {
            self.split_dragging = true;
            self.sidebar_resizing = false;
            self.terminal_resizing = false;
            self.terminal_selecting = false;
            self.mouse_dragging = false;
            self.last_divider_pos_px = metrics.split_divider.map(|d| match d.axis {
                SplitAxis::Vertical => d.line_rect_px[0].round() as i32,
                SplitAxis::Horizontal => d.line_rect_px[1].round() as i32,
            });
            return true;
        }

        // 2b. Terminal pane click.
        if !self.palette.is_open() && metrics.contains_terminal(x as f32, y as f32) {
            self.search_overlay.close();
            self.focus_target = FocusTarget::Terminal;
            self.mouse_dragging = false;
            if metrics.contains_terminal_body(x as f32, y as f32) {
                let grid = self.current_terminal_grid_metrics();
                if let Some((row, col)) = grid.pixel_to_cell_clamped(x as f32, y as f32) {
                    self.terminal_selection.start(row, col);
                    self.terminal_selecting = true;
                } else {
                    self.terminal_selection.clear();
                    self.terminal_selecting = false;
                }
            } else {
                self.terminal_selection.clear();
                self.terminal_selecting = false;
            }
            return true;
        }

        // 3. Per-pane tab bar click.
        if self.handle_tab_bar_click(x, y) {
            self.mouse_dragging = false;
            return true;
        }

        // 4. Sidebar click (mode switcher BEFORE body rows).
        if !self.palette.is_open() && metrics.contains_sidebar(x as f32, y as f32) {
            self.mouse_dragging = false;
            if let Some(sw) = SidebarModeSwitcherLayout::compute(&metrics, self.sidebar_mode) {
                if let Some(new_mode) = sw.hit_test(x as f32, y as f32) {
                    self.sidebar_mode = new_mode;
                    self.focus_target = match new_mode {
                        SidebarMode::Files => FocusTarget::SidebarFiles,
                        SidebarMode::Search => FocusTarget::ProjectSearchInput,
                        SidebarMode::Refs => FocusTarget::ProjectSearchResults,
                    };
                    self.clamp_sidebar_scroll();
                    return true;
                }
                let content_top_y = sw.content_top_y_px();
                match self.sidebar_mode {
                    SidebarMode::Files => {
                        self.focus_target = FocusTarget::SidebarFiles;
                        if let Some(idx) = SidebarLayout::row_at_y_below(
                            &metrics,
                            content_top_y,
                            self.file_tree.scroll_offset(),
                            self.file_tree.rows().len(),
                            y as f32,
                        ) {
                            self.file_tree.select(idx);
                            if let Some(row) = self.file_tree.rows().get(idx).cloned() {
                                if row.is_dir {
                                    self.file_tree.toggle_expand(idx);
                                    self.clamp_file_tree_scroll();
                                } else {
                                    self.open_document_path(&row.path, true);
                                    self.focus_target = FocusTarget::Editor;
                                }
                            }
                        }
                        return true;
                    }
                    SidebarMode::Search => {
                        let focus = self.effective_focus();
                        if let Some(ps) = ProjectSearchLayout::compute_below_y(
                            &self.project_search,
                            &metrics,
                            content_top_y,
                            focus,
                        ) && let Some(hit) = ps.hit_test(x as f32, y as f32)
                        {
                            match hit {
                                ProjectSearchHitTarget::Input => {
                                    self.focus_target = FocusTarget::ProjectSearchInput;
                                    return true;
                                }
                                ProjectSearchHitTarget::CaseSensitiveToggle => {
                                    self.focus_target = FocusTarget::ProjectSearchInput;
                                    if self.project_search.toggle_case_sensitive()
                                        == ProjectSearchAction::TriggerSearch
                                    {
                                        self.trigger_project_search();
                                    }
                                    return true;
                                }
                                ProjectSearchHitTarget::RegexToggle => {
                                    self.focus_target = FocusTarget::ProjectSearchInput;
                                    if self.project_search.toggle_regex()
                                        == ProjectSearchAction::TriggerSearch
                                    {
                                        self.trigger_project_search();
                                    }
                                    return true;
                                }
                                ProjectSearchHitTarget::ResultRow(idx) => {
                                    self.focus_target = FocusTarget::ProjectSearchResults;
                                    if let ProjectSearchAction::OpenHit {
                                        path,
                                        line,
                                        col_start,
                                        col_end,
                                    } = self.project_search.activate_row(idx)
                                    {
                                        self.jump_to_project_hit(&path, line, col_start, col_end);
                                    }
                                    return true;
                                }
                            }
                        }
                        self.focus_target = FocusTarget::ProjectSearchInput;
                        return true;
                    }
                    SidebarMode::Refs => {
                        self.focus_target = FocusTarget::ProjectSearchResults;
                        if let Some(ps) = ProjectSearchLayout::compute_refs_below_y(
                            &self.refs,
                            &metrics,
                            content_top_y,
                        ) && let Some(row_idx) = ps.row_at_y(y as f32)
                        {
                            if let ProjectSearchAction::OpenHit {
                                path,
                                line,
                                col_start,
                                col_end,
                            } = self.refs.activate_row(row_idx)
                            {
                                self.clamp_refs_scroll();
                                self.jump_to_project_hit(&path, line, col_start, col_end);
                            }
                        }
                        return true;
                    }
                }
            }
            return true;
        }

        // 5. Pane editor click.
        if !self.palette.is_open()
            && let Some(pane_idx) = metrics.pane_at(x as f32, y as f32)
            && metrics.pane_editor_contains(pane_idx, x as f32, y as f32)
        {
            let pane_was_active = pane_idx == self.layout.active_pane_index();
            let prev_cursor_line = if pane_was_active {
                Some(self.active_doc().line_col().0)
            } else {
                None
            };
            self.focus_target = FocusTarget::Editor;
            if pane_idx != self.layout.active_pane_index() {
                self.save_active_pane_view_state();
                self.layout.focus_pane(pane_idx);
                self.restore_active_pane_view_state();
                self.after_tab_changed();
            }

            let pane_rect = metrics.panes[pane_idx];
            let scroll_y = self.get_active_scroll_y();
            let char_idx = self.editor_view.pixel_to_char_index_in_pane(
                &pane_rect,
                scroll_y,
                self.active_doc(),
                x,
                y,
            );
            if self.modifiers.alt_key() {
                self.add_cursor_at_action(char_idx);
                self.mouse_dragging = false;
                return true;
            }
            let now = Instant::now();
            let is_double_click = self.last_click_pane == Some(pane_idx)
                && self
                    .last_click_time
                    .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(400))
                && self.last_click_char == Some(char_idx);
            if is_double_click {
                self.active_doc_mut().select_word_at(char_idx);
                self.mouse_dragging = false;
                self.last_click_time = None;
                self.last_click_char = None;
                self.last_click_pane = None;
            } else {
                if pane_was_active
                    && let Some(prev_line) = prev_cursor_line
                {
                    let clicked_line = self.active_doc().rope().char_to_line(char_idx);
                    if clicked_line.abs_diff(prev_line) >= 15 {
                        self.record_nav_origin();
                    }
                }
                let extend = self.modifiers.shift_key();
                self.active_doc_mut().set_cursor_char(char_idx, extend);
                self.mouse_dragging = true;
                self.last_click_time = Some(now);
                self.last_click_char = Some(char_idx);
                self.last_click_pane = Some(pane_idx);
            }
            return true;
        }
        false
    }

    fn handle_left_mouse_release(&mut self) -> bool {
        let mut redraw = false;
        if self.sidebar_resizing {
            self.sidebar_resizing = false;
            self.persist_config_if_safe();
        }
        if self.terminal_resizing {
            self.terminal_resizing = false;
            self.persist_config_if_safe();
            redraw = true;
        }
        if self.split_dragging {
            self.split_dragging = false;
            self.last_divider_pos_px = None;
            redraw = true;
        }
        self.terminal_selecting = false;
        self.mouse_dragging = false;
        redraw
    }

    fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        if self.palette.is_open() {
            return false;
        }
        if self.hover_tooltip.is_visible()
            && let Some(layout) = self.hover_tooltip_layout_for()
            && let Some((x, y)) = self.cursor_pos_px
            && self
                .hover_tooltip
                .contains_px(&layout, x as f32, y as f32)
        {
            let delta_lines = match delta {
                MouseScrollDelta::LineDelta(_, dy) => -dy * 3.0,
                MouseScrollDelta::PixelDelta(pos) => {
                    -(pos.y as f32) / layout.line_height_px.max(1.0)
                }
            };
            self.hover_tooltip
                .scroll_by(delta_lines, layout.max_scroll_lines);
            return true;
        }
        if self.hover_tooltip.is_visible() {
            self.dismiss_hover_tooltip();
        }
        if self.completion_popup.is_visible()
            && let Some(layout) = self.completion_popup_layout_for()
            && let Some((x, y)) = self.cursor_pos_px
        {
            let [px, py, pw, ph] = layout.panel_rect_px;
            if (x as f32) >= px
                && (x as f32) < px + pw
                && (y as f32) >= py
                && (y as f32) < py + ph
            {
                let rows = match delta {
                    MouseScrollDelta::LineDelta(_, dy) => {
                        if dy == 0.0 {
                            0
                        } else {
                            (-dy).round() as isize
                        }
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        (-(pos.y as f32) / layout.row_height_px.max(1.0)).round() as isize
                    }
                };
                self.completion_popup.scroll_by(rows);
                return true;
            }
        }
        if self.code_action_popup.is_visible()
            && let Some(layout) = self.code_action_popup_layout_for()
            && let Some((x, y)) = self.cursor_pos_px
        {
            let [px, py, pw, ph] = layout.panel_rect_px;
            if (x as f32) >= px
                && (x as f32) < px + pw
                && (y as f32) >= py
                && (y as f32) < py + ph
            {
                let rows = match delta {
                    MouseScrollDelta::LineDelta(_, dy) => {
                        if dy == 0.0 { 0 } else { (-dy).round() as isize }
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        (-(pos.y as f32) / layout.row_height_px.max(1.0)).round() as isize
                    }
                };
                self.code_action_popup.scroll_by(rows);
                return true;
            }
        }
        if self.code_action_popup.is_visible() {
            self.code_action_popup.close();
        }
        let metrics = self.current_layout_metrics();
        if let Some((x, y)) = self.cursor_pos_px
            && metrics.contains_sidebar(x as f32, y as f32)
        {
            let lines: isize = match delta {
                MouseScrollDelta::LineDelta(_, dy) => {
                    if dy == 0.0 {
                        0
                    } else {
                        let scaled = (-dy * 3.0).round() as isize;
                        if scaled == 0 {
                            -(dy.signum() as isize)
                        } else {
                            scaled
                        }
                    }
                }
                MouseScrollDelta::PixelDelta(pos) => {
                    let row_px = (SIDEBAR_ROW_HEIGHT_LOGICAL * metrics.scale_factor).max(1.0);
                    (-(pos.y as f32) / row_px).round() as isize
                }
            };
            if lines != 0 {
                match self.sidebar_mode {
                    SidebarMode::Files => {
                        let visible_rows = self.sidebar_visible_rows();
                        self.file_tree.scroll_by(lines, visible_rows);
                    }
                    SidebarMode::Search => {
                        let visible_rows = self.project_search_visible_rows();
                        self.project_search.scroll_by(lines, visible_rows);
                    }
                    SidebarMode::Refs => {
                        let visible_rows = self.refs_visible_rows();
                        self.refs.scroll_by(lines, visible_rows);
                    }
                }
            }
            return true;
        }

        if let Some((x, y)) = self.cursor_pos_px
            && metrics.contains_terminal(x as f32, y as f32)
        {
            let lines: isize = match delta {
                MouseScrollDelta::LineDelta(_, dy) => {
                    if dy == 0.0 {
                        0
                    } else {
                        let scaled = (dy * 3.0).round() as isize;
                        if scaled == 0 {
                            dy.signum() as isize
                        } else {
                            scaled
                        }
                    }
                }
                MouseScrollDelta::PixelDelta(pos) => {
                    let row_px =
                        (self.config.terminal.line_height * metrics.scale_factor).max(1.0);
                    ((pos.y as f32) / row_px).round() as isize
                }
            };
            if lines != 0
                && let Some(ref session) = self.terminal_session
            {
                session.scroll_by(lines);
                return true;
            }
            return false;
        }

        if self.completion_popup.is_visible() {
            self.dismiss_completion_popup();
        }
        let target_pane = self
            .cursor_pos_px
            .and_then(|(x, y)| metrics.pane_at(x as f32, y as f32))
            .unwrap_or(metrics.active_pane_index)
            .min(metrics.pane_count.saturating_sub(1));

        let pane_rect = &metrics.panes[target_pane];
        if target_pane == metrics.active_pane_index {
            let cur_scroll = self.get_active_scroll_y();
            let total_lines = self.active_doc().len_lines();
            let next_scroll = match delta {
                MouseScrollDelta::LineDelta(_, y) => {
                    self.editor_view
                        .scroll_wheel_lines_for_pane(cur_scroll, y, pane_rect, total_lines)
                }
                MouseScrollDelta::PixelDelta(pos) => self
                    .editor_view
                    .scroll_wheel_pixels_for_pane(cur_scroll, pos.y, pane_rect, total_lines),
            };
            self.set_active_scroll_y(next_scroll);
        } else if let Some(pane) = self.layout.pane_mut(target_pane) {
            let buf_id = pane.active_buffer_id();
            let total_lines = self.buffers.get(buf_id).map_or(1, Document::len_lines);
            let entry = pane.view_states.entry(buf_id).or_default();
            let next_scroll = match delta {
                MouseScrollDelta::LineDelta(_, y) => self.editor_view.scroll_wheel_lines_for_pane(
                    entry.scroll_y,
                    y,
                    pane_rect,
                    total_lines,
                ),
                MouseScrollDelta::PixelDelta(pos) => {
                    self.editor_view.scroll_wheel_pixels_for_pane(
                        entry.scroll_y,
                        pos.y,
                        pane_rect,
                        total_lines,
                    )
                }
            };
            entry.scroll_y = next_scroll;
        }
        true
    }

    fn sync_after_editor_change(&mut self, text_mutated: bool) {
        let active_buf = self.layout.active_buffer_id();
        let metrics = self.current_layout_metrics();
        let active_idx = metrics.active_pane_index.min(1);
        let active_pane_rect = metrics.panes[active_idx];
        let (cursor_line, total_lines) = {
            let doc = self.active_doc();
            (doc.line_col().0, doc.len_lines())
        };
        let cur_scroll = self.get_active_scroll_y();
        let next_scroll = self.editor_view.ensure_cursor_visible_in_pane(
            cur_scroll,
            cursor_line,
            &active_pane_rect,
            total_lines,
        );
        self.set_active_scroll_y(next_scroll);

        if text_mutated {
            if let Some(doc) = self.buffers.get(active_buf) {
                self.layout.clamp_pane_views(active_buf, doc);
                if self.layout.is_split() {
                    let sibling_idx = 1 - active_idx;
                    let sibling_rect = metrics.panes[sibling_idx];
                    let sibling_h = self.editor_view.editor_height_logical_for_pane(&sibling_rect);
                    let max_sibling_scroll = self
                        .editor_view
                        .max_scroll_logical_for_height(sibling_h, doc.len_lines());
                    if let Some(sibling_pane) = self.layout.pane_mut(sibling_idx)
                        && let Some(view_state) = sibling_pane.view_states.get_mut(&active_buf)
                    {
                        if !view_state.scroll_y.is_finite() || view_state.scroll_y < 0.0 {
                            view_state.scroll_y = 0.0;
                        } else {
                            view_state.scroll_y = view_state.scroll_y.min(max_sibling_scroll);
                        }
                    }
                }
            }
            if self.search_overlay.is_open()
                && let Some(doc) = self.buffers.get(active_buf)
            {
                self.search_overlay.refresh(doc);
            }
            if let Some(doc) = self.buffers.get(active_buf)
                && let Some(path) = doc.path()
            {
                self.lsp_manager.route_did_change(path, &doc.text());
            }
            self.recompute_git_diff_in_memory(active_buf);
        }
        self.update_window_title();
    }

    fn clipboard_set_text(&mut self, text: &str) {
        if let Some(cb) = &mut self.clipboard {
            let _ = cb.set_text(text.to_string());
        }
    }

    fn clipboard_get_text(&mut self) -> Option<String> {
        let cb = self.clipboard.as_mut()?;
        cb.get_text().ok()
    }
}

impl ApplicationHandler<LumenEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }

        let attrs = Window::default_attributes()
            .with_title(format!("Lumen — {}", self.active_doc().file_name()))
            .with_inner_size(LogicalSize::new(1120.0, 720.0))
            .with_min_inner_size(LogicalSize::new(320.0, 200.0));

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                eprintln!("lumen: failed to create window: {err}");
                event_loop.exit();
                return;
            }
        };

        let saved_scroll = self.get_active_scroll_y();
        let size = window.inner_size();
        let scale = window.scale_factor();
        self.editor_view.resize(
            size.width,
            size.height,
            scale,
            self.active_doc().len_lines(),
        );
        self.update_palette_rows_limit();
        self.clamp_sidebar_scroll();
        self.clamp_all_pane_scrolls_with_active(saved_scroll);

        match GpuRenderer::new(window.clone(), event_loop.owned_display_handle()) {
            Ok(mut renderer) => {
                self.terminal_cell_w_logical = Some(renderer.measure_terminal_cell_width_logical(
                    self.config.terminal.font_size,
                    self.config.terminal.line_height,
                ));
                self.sync_terminal_pty_size();
                self.renderer = Some(renderer);
                self.update_window_title();
                window.request_redraw();
            }
            Err(err) => {
                eprintln!("lumen: GPU initialization failed: {err}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                self.save_session_if_enabled();
                self.shutdown_terminal();
                self.shutdown_git_worker();
                self.shutdown_search_worker();
                self.shutdown_lsp();
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(scale) = self.renderer.as_ref().map(|r| r.window().scale_factor()) {
                    let saved_scroll = self.get_active_scroll_y();
                    self.editor_view.resize(
                        new_size.width,
                        new_size.height,
                        scale,
                        self.active_doc().len_lines(),
                    );
                    self.update_palette_rows_limit();
                    self.clamp_sidebar_scroll();
                    self.clamp_all_pane_scrolls_with_active(saved_scroll);
                    self.sync_terminal_pty_size();
                    if let Some(renderer) = &mut self.renderer {
                        renderer.resize(new_size.width, new_size.height);
                        if new_size.width > 0 && new_size.height > 0 {
                            renderer.window().request_redraw();
                        }
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(size) = self.renderer.as_ref().map(|r| r.window().inner_size()) {
                    let saved_scroll = self.get_active_scroll_y();
                    self.editor_view.resize(
                        size.width,
                        size.height,
                        scale_factor,
                        self.active_doc().len_lines(),
                    );
                    self.update_palette_rows_limit();
                    self.clamp_sidebar_scroll();
                    self.clamp_all_pane_scrolls_with_active(saved_scroll);
                    self.sync_terminal_pty_size();
                    if let Some(renderer) = &self.renderer
                        && size.width > 0
                        && size.height > 0
                    {
                        renderer.window().request_redraw();
                    }
                }
            }
            WindowEvent::Focused(true) => {
                self.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.handle_cursor_moved(position.x, position.y) {
                    self.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_pos_px = None;
                if self.hover_tooltip.is_visible() {
                    self.dismiss_hover_tooltip();
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Back,
                ..
            } => {
                if self.effective_focus() == FocusTarget::Editor {
                    self.navigate_back();
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Forward,
                ..
            } => {
                if self.effective_focus() == FocusTarget::Editor {
                    self.navigate_forward();
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if self.handle_left_mouse_press() {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if self.handle_left_mouse_release() {
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.handle_keyboard(&event) {
                    if self.quit_requested {
                        self.save_session_if_enabled();
                        self.shutdown_terminal();
                        self.shutdown_git_worker();
                        self.shutdown_search_worker();
                        self.shutdown_lsp();
                        event_loop.exit();
                        return;
                    }
                    self.request_redraw();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.handle_mouse_wheel(delta) {
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.expire_status_flash();
                let focus_target = self.effective_focus();
                let status_flash = self.status_flash.as_ref().map(|f| f.message.clone());
                let status_flash_is_error = self.status_flash.as_ref().is_some_and(|f| f.is_error);
                let refs_status = self.refs_status_label();
                let metrics = self.current_layout_metrics();
                let active_buf_id = self.layout.active_buffer_id();
                let active_pane_idx = self.layout.active_pane_index();
                let active_scroll = self.get_active_scroll_y();
                let active_file = self.active_doc().path().map(Path::to_path_buf);

                let pane_count = metrics.pane_count.min(2);
                let mut pane_tabs = Vec::with_capacity(pane_count);
                let mut pane_docs = Vec::with_capacity(pane_count);
                let mut pane_selections: Vec<Vec<Selection>> = Vec::with_capacity(pane_count);
                let mut pane_primaries: Vec<usize> = Vec::with_capacity(pane_count);
                let mut pane_diags = Vec::with_capacity(pane_count);
                let mut pane_markers = Vec::with_capacity(pane_count);
                let mut pane_meta = Vec::with_capacity(pane_count);

                for idx in 0..pane_count {
                    let pane = self.layout.pane(idx).expect("pane index in bounds");
                    let buf_id = pane.active_buffer_id();
                    let doc = self.buffers.get(buf_id).expect("pane buffer exists");
                    let tabs = self.buffers.tab_infos_for(&pane.tabs, pane.active_tab);
                    let diags = doc
                        .path()
                        .map(|p| self.lsp_ui.diagnostics_for_path(p))
                        .unwrap_or(&[]);
                    let markers = if self.config.git.diff_markers {
                        self.git_diffs.get(&buf_id).map(|s| &s.markers)
                    } else {
                        None
                    };
                    let is_active = idx == active_pane_idx;
                    let (scroll_y, cursor_char, selection_anchor) = if is_active {
                        (active_scroll, doc.cursor_char(), doc.selection_anchor())
                    } else {
                        let vs = pane.view_states.get(&buf_id).cloned().unwrap_or_default();
                        let len = doc.len_chars();
                        let clamped_cursor = vs.cursor.min(len);
                        let clamped_anchor = vs.selection_anchor.map(|a| a.min(len));
                        let clamped_scroll = self.editor_view.clamp_scroll_for_pane(
                            vs.scroll_y,
                            &metrics.panes[idx],
                            doc.len_lines(),
                        );
                        (clamped_scroll, clamped_cursor, clamped_anchor)
                    };
                    let show_search_highlights =
                        self.search_overlay.is_open() && buf_id == active_buf_id;

                    let (selections, primary_index) = if is_active {
                        (doc.selections().to_vec(), doc.primary_index())
                    } else {
                        let vs = pane.view_states.get(&buf_id).cloned().unwrap_or_default();
                        if !vs.selections.is_empty() {
                            let len = doc.len_chars();
                            let sels = vs
                                .selections
                                .iter()
                                .map(|s| Selection::new(s.anchor.min(len), s.head.min(len)))
                                .collect::<Vec<_>>();
                            let primary = vs.primary_index.min(sels.len().saturating_sub(1));
                            (sels, primary)
                        } else {
                            let len = doc.len_chars();
                            let head = vs.cursor.min(len);
                            let anchor = vs.selection_anchor.map(|a| a.min(len)).unwrap_or(head);
                            (vec![Selection::new(anchor, head)], 0)
                        }
                    };
                    pane_docs.push(doc);
                    pane_tabs.push(tabs);
                    pane_selections.push(selections);
                    pane_primaries.push(primary_index);
                    pane_diags.push(diags);
                    pane_markers.push(markers);
                    pane_meta.push((
                        scroll_y,
                        cursor_char,
                        selection_anchor,
                        show_search_highlights,
                        is_active,
                    ));
                }

                let show_diff_markers = self.config.git.diff_markers;
                let pane_inputs: Vec<PaneRenderInput<'_>> = (0..pane_count)
                    .map(|idx| PaneRenderInput {
                        doc: pane_docs[idx],
                        tabs: &pane_tabs[idx],
                        scroll_y: pane_meta[idx].0,
                        cursor_char: pane_meta[idx].1,
                        selection_anchor: pane_meta[idx].2,
                        selections: &pane_selections[idx],
                        primary_index: pane_primaries[idx],
                        diagnostics: pane_diags[idx],
                        diff_markers: pane_markers[idx],
                        show_diff_markers,
                        show_search_highlights: pane_meta[idx].3,
                        is_active_pane: pane_meta[idx].4,
                    })
                    .collect();

                let diff_counts = if show_diff_markers {
                    self.git_diffs.get(&active_buf_id).and_then(|s| {
                        let m = &s.markers;
                        if m.added_count == 0 && m.modified_count == 0 && m.deleted_count == 0 {
                            None
                        } else {
                            Some((m.added_count, m.modified_count, m.deleted_count))
                        }
                    })
                } else {
                    None
                };

                let active_lsp_status = self.active_lsp_status();
                let code_actions_supported = self
                    .active_lsp_kind()
                    .is_some_and(|kind| self.lsp_manager.supports_code_actions(kind));
                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let term_render_owned = if self.terminal_visible {
                    let measured_w = renderer.measure_terminal_cell_width_logical(
                        self.config.terminal.font_size,
                        self.config.terminal.line_height,
                    );
                    self.terminal_cell_w_logical = Some(measured_w);
                    let grid = TerminalGridMetrics::compute(
                        metrics.terminal_body_rect_px,
                        self.config.terminal.font_size,
                        self.config.terminal.line_height,
                        Some(measured_w),
                        metrics.scale_factor,
                    );
                    self.terminal_wakeup_pending.store(false, Ordering::Release);
                    self.terminal_session.as_ref().map(|session| {
                        if grid.body_rect_px[2] > 0.0 && grid.body_rect_px[3] > 0.0 {
                            let _ = session.resize(grid.rows, grid.cols);
                        }
                        let snapshot = session.snapshot_visible_rows();
                        let shell_label = session.shell_label().to_string();
                        let cwd_label = session.cwd().to_string_lossy().into_owned();
                        let exit_code = self.terminal_exit_code.or_else(|| session.exit_code());
                        (snapshot, grid, shell_label, cwd_label, exit_code)
                    })
                } else {
                    None
                };

                let term_input = term_render_owned.as_ref().map(
                    |(snapshot, grid, shell_label, cwd_label, exit_code)| TerminalRenderInput {
                        snapshot,
                        grid,
                        selection: &self.terminal_selection,
                        shell_label: shell_label.as_str(),
                        cwd_label: cwd_label.as_str(),
                        exit_code: *exit_code,
                        font_size: self.config.terminal.font_size,
                        line_height: self.config.terminal.line_height,
                        focused: focus_target == FocusTarget::Terminal,
                        resizing: self.terminal_resizing,
                    },
                );

                match renderer.render(
                    &pane_inputs,
                    &metrics,
                    &self.editor_view,
                    &mut self.highlighter,
                    &self.search_overlay,
                    &self.palette,
                    &self.completion_popup,
                    &self.hover_tooltip,
                    &self.code_action_popup,
                    &self.file_tree,
                    active_file.as_deref(),
                    self.sidebar_mode,
                    &self.project_search,
                    &self.refs,
                    &refs_status,
                    &self.rename_popup,
                    code_actions_supported,
                    self.split_dragging,
                    focus_target,
                    &active_lsp_status,
                    self.git_branch.as_deref(),
                    diff_counts,
                    term_input,
                    &self.resolved_theme,
                    status_flash.as_deref(),
                    status_flash_is_error,
                ) {
                    RenderOutcome::Rendered => {
                        self.recovery_redraws = 0;
                    }
                    RenderOutcome::SkippedZeroSize | RenderOutcome::SkippedOccludedOrTimeout => {}
                    RenderOutcome::NeedsRecoveryRedraw => {
                        if self.recovery_redraws < MAX_RECOVERY_REDRAWS {
                            self.recovery_redraws += 1;
                            renderer.window().request_redraw();
                        }
                    }
                    RenderOutcome::Fatal(err) => {
                        eprintln!("lumen: fatal render error: {err}");
                        event_loop.exit();
                    }
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: LumenEvent) {
        match event {
            LumenEvent::Lsp {
                kind,
                session_id,
                event: lsp_event,
            } => match self.lsp_ui.apply_kind_event(kind, session_id, lsp_event) {
                LspEventAction::Ignored => {}
                LspEventAction::Redraw => {
                    self.request_redraw();
                }
                LspEventAction::InitializedOpenCurrent => {
                    self.request_redraw();
                }
                LspEventAction::JumpToDefinition(loc) => {
                    self.record_nav_origin();
                    let same_file = self
                        .active_doc()
                        .path()
                        .is_some_and(|cur| normalize_path(cur) == normalize_path(&loc.path));
                    let opened = if same_file {
                        true
                    } else {
                        self.open_document_path(&loc.path, false)
                    };
                    if opened {
                        let (cursor_line, total_lines) = {
                            let doc = self.active_doc_mut();
                            doc.set_cursor_line_col(loc.line, loc.col);
                            (doc.line_col().0, doc.len_lines())
                        };
                        let pane_rect = self.active_pane_rect();
                        let centered = self.editor_view.center_on_line_in_pane(
                            &pane_rect,
                            cursor_line,
                            total_lines,
                        );
                        self.set_active_scroll_y(centered);
                        self.update_window_title();
                        self.request_redraw();
                    }
                }
                LspEventAction::CompletionResult {
                    request_id,
                    items,
                    is_incomplete,
                } => {
                    if let Some(pending) = self.active_completion_request.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.active_completion_request = None;
                        self.apply_completion_result(
                            pending.generation,
                            pending.buffer_id,
                            pending.pane_id,
                            pending.origin,
                            items,
                            is_incomplete,
                        );
                    }
                }
                LspEventAction::HoverResult { request_id, info } => {
                    if let Some(pending) = self.active_hover_request.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.active_hover_request = None;
                        self.apply_hover_result(
                            pending.generation,
                            pending.buffer_id,
                            pending.pane_id,
                            pending.line,
                            pending.col,
                            info,
                        );
                    }
                }
                LspEventAction::ReferencesResult {
                    request_id,
                    locations,
                    error,
                } => {
                    if let Some(pending) = self.pending_references.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_references = None;
                        self.apply_references_result(
                            pending.generation,
                            pending.buffer_id,
                            locations,
                            error,
                        );
                    }
                }
                LspEventAction::PrepareRenameResult {
                    request_id,
                    range,
                    placeholder,
                    error,
                } => {
                    if let Some(pending) = self.pending_prepare_rename.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_prepare_rename = None;
                        self.apply_prepare_rename_result(
                            pending.generation,
                            pending.buffer_id,
                            pending.pane_id,
                            pending.line,
                            pending.col,
                            range,
                            placeholder,
                            error,
                        );
                    }
                }
                LspEventAction::RenameResult {
                    request_id,
                    edits_by_path,
                    unsupported_ops,
                    error,
                } => {
                    if let Some(pending) = self.pending_rename.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_rename = None;
                        self.apply_rename_result(
                            pending.generation,
                            pending.new_name,
                            edits_by_path,
                            unsupported_ops,
                            error,
                        );
                    }
                }
                LspEventAction::DocumentSymbolsResult {
                    request_id,
                    symbols,
                    error,
                } => {
                    if let Some(pending) = self.pending_symbols.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_symbols = None;
                        self.apply_document_symbols_result(
                            pending.generation,
                            pending.buffer_id,
                            symbols,
                            error,
                        );
                    }
                }
                LspEventAction::CodeActionsResult {
                    request_id,
                    actions,
                    error,
                } => {
                    if let Some(pending) = self.pending_code_actions.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_code_actions = None;
                        self.apply_code_actions_result(
                            pending.generation,
                            pending.buffer_id,
                            pending.pane_id,
                            actions,
                            error,
                        );
                    }
                }
                LspEventAction::CodeActionResolved {
                    request_id,
                    action,
                    error,
                } => {
                    if let Some(pending) = self.pending_resolve_action.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_resolve_action = None;
                        if pending.generation
                            != self.code_action_resolve_generation.load(Ordering::Acquire)
                        {
                            return;
                        }
                        if let Some(err) = error {
                            self.set_error_flash(
                                format!("Resolve failed: {err}"),
                                Duration::from_secs(5),
                            );
                        } else if let Some(action) = action {
                            self.finish_code_action_execution(kind, action);
                        } else {
                            self.set_error_flash("Empty resolved code action", Duration::from_secs(4));
                        }
                        self.request_redraw();
                    }
                }
                LspEventAction::ExecuteCommandResult {
                    request_id,
                    ok,
                    error,
                } => {
                    if let Some(pending) = self.pending_execute_command.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_execute_command = None;
                        if pending.generation
                            != self.code_action_resolve_generation.load(Ordering::Acquire)
                        {
                            return;
                        }
                        if ok && error.is_none() {
                            self.set_status_flash(
                                format!("Applied: {}", pending.title),
                                Duration::from_secs(4),
                            );
                        } else {
                            let msg = error.unwrap_or_else(|| "command failed".to_string());
                            self.set_error_flash(
                                format!("Command failed: {msg}"),
                                Duration::from_secs(5),
                            );
                        }
                        self.request_redraw();
                    }
                }
                LspEventAction::FormatResult {
                    request_id,
                    edits,
                    timed_out,
                    error,
                } => {
                    if let Some(pending) = self.pending_formatting.clone()
                        && pending.kind == kind
                        && pending.request_id == request_id
                    {
                        self.pending_formatting = None;
                        self.apply_format_result(
                            pending.generation,
                            pending.buffer_id,
                            pending.doc_revision,
                            pending.save_after,
                            edits,
                            timed_out,
                            error,
                        );
                    }
                }
            },
            LumenEvent::CompletionResult {
                generation,
                buffer_id,
                items,
                is_incomplete,
            } => {
                if let Some(pending) = self.active_completion_request.take() {
                    self.apply_completion_result(
                        generation,
                        buffer_id,
                        pending.pane_id,
                        pending.origin,
                        items,
                        is_incomplete,
                    );
                }
            }
            LumenEvent::HoverResult {
                generation,
                buffer_id,
                line,
                col,
                info,
            } => {
                if let Some(pending) = self.active_hover_request.take() {
                    self.apply_hover_result(
                        generation,
                        pending.buffer_id,
                        pending.pane_id,
                        line,
                        col,
                        info,
                    );
                } else {
                    let _ = buffer_id;
                }
            }
            LumenEvent::CompletionDwell {
                generation,
                kind,
                path,
                buffer_id,
                pane_id,
                line,
                col,
            } => {
                if generation == self.completion_generation.load(Ordering::Acquire)
                    && self.config.lsp.auto_complete
                    && self.buffers.contains(buffer_id)
                {
                    let origin = self
                        .buffers
                        .get(buffer_id)
                        .and_then(|doc| doc.line_str(line))
                        .map(|line_str| char_col_to_utf16(&line_str, col))
                        .unwrap_or(0);
                    self.request_completion_now(
                        generation,
                        kind,
                        path,
                        buffer_id,
                        pane_id,
                        line,
                        col,
                        (line, origin),
                    );
                }
            }
            LumenEvent::HoverDwell {
                generation,
                kind,
                path,
                buffer_id,
                pane_id,
                line,
                col,
            } => {
                if generation == self.hover_generation.load(Ordering::Acquire)
                    && self.config.lsp.hover_on_mouse
                    && self.buffers.contains(buffer_id)
                    && self
                        .layout
                        .pane(pane_id)
                        .is_some_and(|pane| pane.active_buffer_id() == buffer_id)
                {
                    self.request_hover_now(
                        generation,
                        kind,
                        path,
                        buffer_id,
                        pane_id,
                        line,
                        col,
                    );
                }
            }
            LumenEvent::ReferencesResult {
                generation,
                buffer_id,
                locations,
                error,
            } => {
                if self.pending_references.take().is_some() {
                    self.apply_references_result(generation, buffer_id, locations, error);
                }
            }
            LumenEvent::PrepareRenameResult {
                generation,
                buffer_id,
                range,
                placeholder,
                error,
            } => {
                if let Some(pending) = self.pending_prepare_rename.take() {
                    self.apply_prepare_rename_result(
                        generation,
                        pending.buffer_id,
                        pending.pane_id,
                        pending.line,
                        pending.col,
                        range,
                        placeholder,
                        error,
                    );
                } else {
                    let _ = buffer_id;
                }
            }
            LumenEvent::RenameResult {
                generation,
                buffer_id,
                new_name,
                edits_by_path,
                unsupported_ops,
                error,
            } => {
                let _ = buffer_id;
                if self.pending_rename.take().is_some() {
                    self.apply_rename_result(
                        generation,
                        new_name,
                        edits_by_path,
                        unsupported_ops,
                        error,
                    );
                }
            }
            LumenEvent::DocumentSymbolsResult {
                generation,
                buffer_id,
                symbols,
                error,
            } => {
                if self.pending_symbols.take().is_some() {
                    self.apply_document_symbols_result(
                        generation, buffer_id, symbols, error,
                    );
                }
            }
            LumenEvent::CodeActionsResult {
                generation,
                buffer_id,
                actions,
                error,
            } => {
                if let Some(pending) = self.pending_code_actions.take() {
                    self.apply_code_actions_result(
                        generation,
                        buffer_id,
                        pending.pane_id,
                        actions,
                        error,
                    );
                }
            }
            LumenEvent::CodeActionResolved {
                generation,
                buffer_id,
                action,
                error,
            } => {
                let _ = buffer_id;
                if let Some(pending) = self.pending_resolve_action.take() {
                    if generation == self.code_action_resolve_generation.load(Ordering::Acquire) {
                        if let Some(err) = error {
                            self.set_error_flash(format!("Resolve failed: {err}"), Duration::from_secs(5));
                        } else if let Some(action) = action {
                            self.finish_code_action_execution(pending.kind, action);
                        }
                    }
                }
            }
            LumenEvent::ExecuteCommandResult {
                generation,
                ok,
                error,
            } => {
                if let Some(pending) = self.pending_execute_command.take() {
                    if generation == self.code_action_resolve_generation.load(Ordering::Acquire) {
                        if ok && error.is_none() {
                            self.set_status_flash(
                                format!("Applied: {}", pending.title),
                                Duration::from_secs(4),
                            );
                        } else {
                            let msg = error.unwrap_or_else(|| "command failed".to_string());
                            self.set_error_flash(format!("Command failed: {msg}"), Duration::from_secs(5));
                        }
                        self.request_redraw();
                    }
                }
            }
            LumenEvent::FormatResult {
                generation,
                buffer_id,
                doc_revision,
                edits,
                save_after,
                timed_out,
                error,
            } => {
                if self.pending_formatting.take().is_some() {
                    self.apply_format_result(
                        generation,
                        buffer_id,
                        doc_revision,
                        save_after,
                        edits,
                        timed_out,
                        error,
                    );
                }
            }
            LumenEvent::ProjectSearchProgress {
                generation,
                groups,
                done,
                truncated,
                error,
            } => {
                if self
                    .project_search
                    .apply_progress(generation, groups, done, truncated, error)
                {
                    self.clamp_project_search_scroll();
                    self.request_redraw();
                }
            }
            LumenEvent::TerminalOutput => {
                if self.terminal_visible {
                    self.request_redraw();
                }
            }
            LumenEvent::TerminalExited { exit_code } => {
                let _ = exit_code;
                if let Some(current_exit) =
                    self.terminal_session.as_ref().and_then(|s| s.exit_code())
                {
                    self.terminal_exit_code = Some(current_exit);
                    if self.terminal_visible {
                        self.request_redraw();
                    }
                }
            }
            LumenEvent::GitHeadLoaded {
                buffer_id,
                path,
                generation,
                head_text,
                is_untracked,
            } => {
                if self.apply_git_head_loaded(
                    buffer_id,
                    path,
                    generation,
                    head_text,
                    is_untracked,
                ) {
                    self.request_redraw();
                }
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.save_session_if_enabled();
        self.shutdown_terminal();
        self.shutdown_git_worker();
        self.shutdown_search_worker();
        self.shutdown_lsp();
    }
}


fn primary_line_col(doc: &Document) -> (usize, usize) {
    let pos = doc.cursor_char().min(doc.len_chars());
    let rope = doc.rope();
    let line = rope.char_to_line(pos);
    (line, pos - rope.line_to_char(line))
}

fn detect_branch_for_doc_or_root(
    active_path: Option<&Path>,
    workspace_root: &Path,
) -> Option<String> {
    let target = active_path.unwrap_or(workspace_root);
    detect_git_branch(target)
}

#[cfg(test)]
impl App {
    fn new_for_test(doc: Document, workspace_root: PathBuf) -> Self {
        Self::new_with_config(doc, workspace_root, LumenConfig::default(), None)
    }

    fn new_with_config(
        doc: Document,
        workspace_root: PathBuf,
        config: LumenConfig,
        config_warning: Option<String>,
    ) -> Self {
        Self::new_with_config_internal(doc, workspace_root, config, config_warning, None)
    }

    fn new_with_config_and_path(
        doc: Document,
        workspace_root: PathBuf,
        config: LumenConfig,
        config_warning: Option<String>,
        config_path: PathBuf,
    ) -> Self {
        Self::new_with_config_internal(
            doc,
            workspace_root,
            config,
            config_warning,
            Some(config_path),
        )
    }

    fn new_with_config_internal(
        doc: Document,
        workspace_root: PathBuf,
        mut config: LumenConfig,
        config_warning: Option<String>,
        config_path_override: Option<PathBuf>,
    ) -> Self {
        config.sanitize();
        let config_load_had_error = config_warning.is_some();
        let buffers = BufferManager::from_document(doc);
        let initial_id = buffers.buffer_ids()[0];
        let layout = WorkspaceLayoutState::new(initial_id);
        let git_branch = detect_branch_for_doc_or_root(
            buffers.get(initial_id).and_then(Document::path),
            &workspace_root,
        );
        let file_tree = FileTree::new(&workspace_root);
        let resolved_theme = ResolvedTheme::from_config(&config.theme);
        let project_search =
            ProjectSearchPanelState::new(config.search.case_sensitive, config.search.use_regex);
        let refs = ProjectSearchPanelState::new(false, false);
        let lsp_manager = LspManager::with_config(config.lsp.clone());
        let mut app = Self {
            buffers,
            layout,
            active_scroll_y: 0.0,
            last_synced_editor_scroll: 0.0,
            editor_view: EditorView::default(),
            highlighter: SyntaxHighlighter::new(),
            workspace_index: WorkspaceIndex::new(workspace_root),
            file_tree,
            sidebar_mode: SidebarMode::Files,
            project_search,
            refs,
            search_tx: None,
            search_generation: Arc::new(AtomicU64::new(0)),
            palette: PaletteState::new(),
            search_overlay: SearchOverlayState::new(),
            focus_target: FocusTarget::Editor,
            config,
            config_load_had_error,
            resolved_theme,
            status_flash: None,
            sidebar_resizing: false,
            split_dragging: false,
            last_divider_pos_px: None,
            quit_requested: false,
            config_path_override,
            git_branch,
            cursor_pos_px: None,
            mouse_dragging: false,
            last_click_time: None,
            last_click_char: None,
            last_click_pane: None,
            clipboard: None,
            lsp_manager,
            lsp_ui: LspUiState::new(),
            completion_popup: CompletionPopupState::new(),
            hover_tooltip: HoverTooltipState::new(),
            rename_popup: RenamePopupState::new(),
            code_action_popup: CodeActionPopupState::new(),
            completion_generation: Arc::new(AtomicU64::new(0)),
            hover_generation: Arc::new(AtomicU64::new(0)),
            references_generation: Arc::new(AtomicU64::new(0)),
            rename_generation: Arc::new(AtomicU64::new(0)),
            symbols_generation: Arc::new(AtomicU64::new(0)),
            code_actions_generation: Arc::new(AtomicU64::new(0)),
            code_action_resolve_generation: Arc::new(AtomicU64::new(0)),
            formatting_generation: Arc::new(AtomicU64::new(0)),
            ui_debounce_tx: None,
            active_completion_request: None,
            active_hover_request: None,
            pending_references: None,
            pending_prepare_rename: None,
            pending_rename: None,
            pending_symbols: None,
            pending_code_actions: None,
            pending_resolve_action: None,
            pending_execute_command: None,
            pending_formatting: None,
            goto_line_origin: None,
            palette_symbols_buffer: None,
            nav_history: NavigationHistory::new(),
            session_disabled: false,
            event_sink: None,
            terminal_session: None,
            terminal_visible: false,
            terminal_resizing: false,
            terminal_selecting: false,
            terminal_selection: TerminalSelection::new(),
            terminal_exit_code: None,
            terminal_wakeup_pending: Arc::new(AtomicBool::new(false)),
            terminal_cell_w_logical: None,
            git_diffs: HashMap::new(),
            next_git_generation: 0,
            git_latest_gen: Arc::new(Mutex::new(HashMap::new())),
            git_tx: None,
            modifiers: ModifiersState::empty(),
            renderer: None,
            recovery_redraws: 0,
        };
        app.apply_config_to_view();
        if let Some(w) = config_warning {
            app.set_status_flash(w, Duration::from_secs(6));
        }
        app
    }

    fn attach_test_search_worker(&mut self) -> mpsc::Receiver<LumenEvent> {
        let (ev_tx, ev_rx) = mpsc::channel();
        let tx = spawn_project_search_worker(
            SearchEventSink::Channel(ev_tx),
            Arc::clone(&self.search_generation),
        );
        self.search_tx = Some(tx);
        ev_rx
    }

    fn drain_test_search_events(&mut self, rx: &mpsc::Receiver<LumenEvent>, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
                Ok(LumenEvent::ProjectSearchProgress {
                    generation,
                    groups,
                    done,
                    truncated,
                    error,
                }) => {
                    let applied = self
                        .project_search
                        .apply_progress(generation, groups, done, truncated, error);
                    if applied && done && !self.project_search.is_searching() {
                        break;
                    }
                }
                Ok(LumenEvent::Lsp { .. })
                | Ok(LumenEvent::CompletionResult { .. })
                | Ok(LumenEvent::HoverResult { .. })
                | Ok(LumenEvent::CompletionDwell { .. })
                | Ok(LumenEvent::HoverDwell { .. })
                | Ok(LumenEvent::ReferencesResult { .. })
                | Ok(LumenEvent::PrepareRenameResult { .. })
                | Ok(LumenEvent::RenameResult { .. })
                | Ok(LumenEvent::DocumentSymbolsResult { .. })
                | Ok(LumenEvent::CodeActionsResult { .. })
                | Ok(LumenEvent::CodeActionResolved { .. })
                | Ok(LumenEvent::ExecuteCommandResult { .. })
                | Ok(LumenEvent::FormatResult { .. })
                | Ok(LumenEvent::TerminalOutput)
                | Ok(LumenEvent::TerminalExited { .. })
                | Ok(LumenEvent::GitHeadLoaded { .. }) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if !self.project_search.is_searching() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_core::{DiagnosticItem, DiagnosticSeverity, Language, SearchConfig};
    use lumen_lsp::{LocationTarget, PositionEncoding};
    use lumen_ui::project_search_ui::SearchResultRow;

    fn key_char(ch: &str) -> Key {
        Key::Character(ch.into())
    }

    fn send_key(app: &mut App, mods: ModifiersState, key: Key, text: Option<&str>) -> bool {
        app.modifiers = mods;
        app.handle_key_input(ElementState::Pressed, &key, text)
    }

    fn send_key_with_physical(
        app: &mut App,
        mods: ModifiersState,
        key: Key,
        physical: Option<PhysicalKey>,
        text: Option<&str>,
    ) -> bool {
        app.modifiers = mods;
        app.handle_key_input_with_physical(ElementState::Pressed, &key, physical, text)
    }

    #[test]
    fn stale_session_events_are_ignored_across_rapid_off_on_toggle() {
        let mut state = LspUiState::new();
        assert_eq!(state.status, LspStatus::Off);

        // Session 1 starts.
        let s1 = state.begin_start();
        assert_eq!(state.status, LspStatus::Starting);
        assert_eq!(
            state.apply_event(
                s1,
                LspEvent::Initialized {
                    position_encoding: PositionEncoding::Utf16
                }
            ),
            LspEventAction::InitializedOpenCurrent
        );
        assert_eq!(state.status, LspStatus::Ready { error_count: 0 });
        state.pending_definition_id = Some(42);

        // Toggle OFF -> increments session_id, clears diagnostics, resets status to Off.
        state.shutdown_reset();
        assert_eq!(state.status, LspStatus::Off);
        assert!(!state.enabled);

        // Rapid toggle ON -> starts Session 2 while Session 1's Exited/Error/Diagnostics are still queued.
        let s2 = state.begin_start();
        assert_ne!(s1, s2);
        assert_eq!(state.status, LspStatus::Starting);

        // Stale events from Session 1 must be ignored and must NOT clobber Session 2!
        assert_eq!(
            state.apply_event(s1, LspEvent::Exited { clean: true }),
            LspEventAction::Ignored
        );
        assert_eq!(
            state.apply_event(s1, LspEvent::Exited { clean: false }),
            LspEventAction::Ignored
        );
        assert_eq!(
            state.apply_event(
                s1,
                LspEvent::Error {
                    message: "old session error".to_string()
                }
            ),
            LspEventAction::Ignored
        );
        assert_eq!(
            state.apply_event(
                s1,
                LspEvent::Initialized {
                    position_encoding: PositionEncoding::Utf8
                }
            ),
            LspEventAction::Ignored
        );
        let test_path = PathBuf::from("/tmp/stale_session_test.rs");
        assert_eq!(
            state.apply_event(
                s1,
                LspEvent::Diagnostics {
                    path: test_path.clone(),
                    diagnostics: vec![DiagnosticItem {
                        line: 0,
                        col_start: 0,
                        col_end: 5,
                        severity: DiagnosticSeverity::Error,
                        message: "stale".to_string(),
                    }],
                }
            ),
            LspEventAction::Ignored
        );
        assert_eq!(
            state.apply_event(
                s1,
                LspEvent::DefinitionResult {
                    request_id: 42,
                    target: Some(LocationTarget {
                        path: test_path.clone(),
                        line: 10,
                        col: 2,
                    }),
                }
            ),
            LspEventAction::Ignored
        );
        assert_eq!(state.status, LspStatus::Starting);
        assert_eq!(state.diagnostic_store.total_error_count(), 0);

        // Current Session 2 events are processed normally.
        assert_eq!(
            state.apply_event(
                s2,
                LspEvent::Initialized {
                    position_encoding: PositionEncoding::Utf16
                }
            ),
            LspEventAction::InitializedOpenCurrent
        );
        assert_eq!(state.status, LspStatus::Ready { error_count: 0 });
    }

    #[test]
    fn multi_tab_scroll_dedup_click_and_search_jump_flow() {
        let base = std::env::temp_dir().join(format!("lumen_app_m4_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::write(base.join(".git/HEAD"), "ref: refs/heads/feat/ui-m4\n").unwrap();

        let long_a: String = (0..120)
            .map(|i| format!("line {i} alpha\n"))
            .collect();
        let long_b: String = (0..120)
            .map(|i| format!("row {i} beta\n"))
            .collect();
        let path_a = base.join("alpha.rs");
        let path_b = base.join("beta.rs");
        std::fs::write(&path_a, &long_a).unwrap();
        std::fs::write(&path_b, &long_b).unwrap();

        let doc_a = Document::open_file(&path_a).unwrap();
        let mut app = App::new_for_test(doc_a, base.clone());
        assert_eq!(app.git_branch.as_deref(), Some("feat/ui-m4"));
        assert_eq!(app.buffers.len(), 1);

        // Scroll tab 0 down, then open tab 1 via open_document_path.
        app.editor_view
            .set_scroll_y_logical(300.0, app.active_doc().len_lines());
        assert_eq!(app.editor_view.scroll_y_logical(), 300.0);

        assert!(app.open_document_path(&path_b, true));
        assert_eq!(app.buffers.len(), 2);
        assert_eq!(app.layout.active_pane().active_tab, 1);
        assert_eq!(app.editor_view.scroll_y_logical(), 0.0);

        // Scroll tab 1, then re-open path_a: should deduplicate and restore tab 0's scroll.
        app.editor_view
            .set_scroll_y_logical(140.0, app.active_doc().len_lines());
        assert!(app.open_document_path(&path_a, true));
        assert_eq!(app.buffers.len(), 2);
        assert_eq!(app.layout.active_pane().active_tab, 0);
        assert_eq!(app.editor_view.scroll_y_logical(), 300.0);

        // Clicking on tab 1 in the tab bar should switch back to tab 1 and restore 140.0.
        let pane = app.layout.active_pane();
        let tabs = app.buffers.tab_infos_for(&pane.tabs, pane.active_tab);
        let layout = TabBarLayout::compute(&tabs, 1280.0, 1.0);
        let tab1_rect = layout.items[1].rect_px;
        assert!(app.handle_tab_bar_click(
            (tab1_rect[0] + tab1_rect[2] * 0.5) as f64,
            (tab1_rect[1] + tab1_rect[3] * 0.5) as f64
        ));
        assert_eq!(app.layout.active_pane().active_tab, 1);
        assert_eq!(app.editor_view.scroll_y_logical(), 140.0);

        // Search overlay open, type, jump, and center_on_line on tab 1.
        app.active_doc_mut().set_cursor_line_col(50, 0);
        let active_id = app.layout.active_buffer_id();
        app.search_overlay
            .open(app.buffers.get(active_id).unwrap());
        if let SearchOverlayAction::JumpTo(m) = app
            .search_overlay
            .handle_text("beta", app.buffers.get(active_id).unwrap())
        {
            app.jump_to_match(m);
        }
        assert_eq!(app.search_overlay.counter_label(), "51/120");
        assert_eq!(app.active_doc().line_col().0, 50);
        assert!(app.editor_view.scroll_y_logical() > 200.0);

        // Cycling next/prev match updates cursor line.
        let next_m = app.search_overlay.next_match().unwrap();
        app.jump_to_match(next_m);
        assert_eq!(app.active_doc().line_col().0, 51);

        // Switching to tab 0 while search overlay is open refreshes search matches for tab 0.
        assert!(app.switch_to_tab(0));
        assert_eq!(app.search_overlay.matches().len(), 0);
        assert_eq!(app.search_overlay.counter_label(), "0/0");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn close_active_tab_resyncs_lsp_error_count_and_clears_tab_scroll() {
        let base = std::env::temp_dir().join(format!("lumen_app_lsp_close_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_a = base.join("a.rs");
        let file_b = base.join("b.rs");
        std::fs::write(&file_a, "fn a() {}\n").unwrap();
        std::fs::write(&file_b, "fn b() {}\n").unwrap();

        let doc_a = Document::open_file(&file_a).unwrap();
        let mut app = App::new_for_test(doc_a, base.clone());
        assert!(app.open_document_path(&file_b, true));
        let tab_b_id = app.layout.active_buffer_id();
        app.layout.active_pane_mut().view_states.insert(
            tab_b_id,
            lumen_core::PaneViewState {
                scroll_y: 42.0,
                cursor: 0,
                selection_anchor: None,
                ..Default::default()
            },
        );

        let s1 = app.lsp_ui.begin_start();
        assert_eq!(
            app.lsp_ui.apply_event(
                s1,
                LspEvent::Initialized {
                    position_encoding: PositionEncoding::Utf16
                }
            ),
            LspEventAction::InitializedOpenCurrent
        );
        app.lsp_ui.apply_event(
            s1,
            LspEvent::Diagnostics {
                path: file_a.clone(),
                diagnostics: vec![DiagnosticItem {
                    line: 0,
                    col_start: 0,
                    col_end: 2,
                    severity: DiagnosticSeverity::Error,
                    message: "err a".to_string(),
                }],
            },
        );
        app.lsp_ui.apply_event(
            s1,
            LspEvent::Diagnostics {
                path: file_b.clone(),
                diagnostics: vec![
                    DiagnosticItem {
                        line: 0,
                        col_start: 0,
                        col_end: 2,
                        severity: DiagnosticSeverity::Error,
                        message: "err b1".to_string(),
                    },
                    DiagnosticItem {
                        line: 0,
                        col_start: 3,
                        col_end: 5,
                        severity: DiagnosticSeverity::Error,
                        message: "err b2".to_string(),
                    },
                ],
            },
        );
        assert_eq!(app.lsp_ui.status, LspStatus::Ready { error_count: 3 });

        // Closing active tab (file_b) clears its diagnostics, resyncs Ready error_count to 1,
        // and removes its saved view_state entry.
        app.close_active_tab();
        assert_eq!(app.buffers.len(), 1);
        assert!(!app.layout.active_pane().view_states.contains_key(&tab_b_id));
        assert_eq!(app.lsp_ui.status, LspStatus::Ready { error_count: 1 });

        // Closing the last tab replaces with fresh untitled and drops error_count to 0.
        app.close_active_tab();
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(app.active_doc().file_name(), "untitled");
        assert_eq!(app.lsp_ui.status, LspStatus::Ready { error_count: 0 });

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn open_document_path_on_already_active_tab_preserves_scroll() {
        let base =
            std::env::temp_dir().join(format!("lumen_app_active_scroll_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let long_text: String = (0..150).map(|i| format!("line {i}\n")).collect();
        let file_a = base.join("active.rs");
        std::fs::write(&file_a, &long_text).unwrap();

        let doc_a = Document::open_file(&file_a).unwrap();
        let mut app = App::new_for_test(doc_a, base.clone());
        let active_id = app.layout.active_buffer_id();

        app.editor_view
            .set_scroll_y_logical(260.0, app.active_doc().len_lines());
        assert_eq!(app.editor_view.scroll_y_logical(), 260.0);

        // Re-opening the already-active path must not reset or overwrite its scroll offset.
        assert!(app.open_document_path(&file_a, true));
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(app.layout.active_buffer_id(), active_id);
        assert_eq!(app.editor_view.scroll_y_logical(), 260.0);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sidebar_toggle_focus_resize_drag_persistence_and_broken_config_safety() {
        let base = std::env::temp_dir().join(format!("lumen_app_m6_sb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        let file_a = base.join("src/main.rs");
        let file_b = base.join("Cargo.toml");
        std::fs::write(&file_a, "fn main() {}\n").unwrap();
        std::fs::write(&file_b, "[package]\n").unwrap();
        let cfg_path = base.join("lumen/config.toml");

        let mut app = App::new_with_config_and_path(
            Document::open_file(&file_b).unwrap(),
            base.clone(),
            LumenConfig::default(),
            None,
            cfg_path.clone(),
        );
        app.editor_view
            .resize(1280, 720, 1.0, app.active_doc().len_lines());
        assert!(!app.editor_view.sidebar_visible());
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // Ctrl+B opens sidebar and persists config.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("b"), None));
        assert!(app.editor_view.sidebar_visible());
        assert!(cfg_path.exists());
        let (loaded, warn) = lumen_core::load_config_from_path(&cfg_path);
        assert!(warn.is_none());
        assert!(loaded.ui.sidebar_visible);

        // Resize drag on the 4px handle clamps 160..=480 and persists on mouse release.
        let m = app.editor_view.metrics(1);
        let handle_x = m.sidebar_w_px as f64;
        let handle_y = (m.editor_top_y_px + 20.0) as f64;
        app.handle_cursor_moved(handle_x, handle_y);
        assert!(!app.handle_left_mouse_press());
        assert!(app.sidebar_resizing);
        assert!(app.handle_cursor_moved(320.0, handle_y));
        assert_eq!(app.editor_view.sidebar_width_logical(), 320.0);
        assert!(app.handle_cursor_moved(900.0, handle_y));
        assert_eq!(app.editor_view.sidebar_width_logical(), 480.0);
        app.handle_left_mouse_release();
        assert!(!app.sidebar_resizing);

        let (loaded_after_drag, _) = lumen_core::load_config_from_path(&cfg_path);
        assert_eq!(loaded_after_drag.ui.sidebar_width, 480.0);

        // Ctrl+Shift+E shows/focuses sidebar even when palette or search is open.
        let active_id = app.layout.active_buffer_id();
        app.search_overlay
            .open(app.buffers.get(active_id).unwrap());
        assert_eq!(app.effective_focus(), FocusTarget::Search);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("e"),
            None
        ));
        assert!(!app.search_overlay.is_open());
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.sidebar_mode, SidebarMode::Files);
        assert_eq!(app.focus_target, FocusTarget::SidebarFiles);
        assert_eq!(app.effective_focus(), FocusTarget::SidebarFiles);

        // Ctrl+B hides sidebar and resets focus back to Editor.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("b"), None));
        assert!(!app.editor_view.sidebar_visible());
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // Broken config preservation: if config_load_had_error is true, Ctrl+B/resize MUST NOT overwrite broken TOML.
        let broken_toml = "invalid = [toml\n";
        std::fs::write(&cfg_path, broken_toml).unwrap();
        let (fallback_cfg, warn) = lumen_core::load_config_from_path(&cfg_path);
        assert!(warn.is_some());
        let mut broken_app = App::new_with_config_and_path(
            Document::open_file(&file_b).unwrap(),
            base.clone(),
            fallback_cfg,
            warn,
            cfg_path.clone(),
        );
        assert!(broken_app.config_load_had_error);
        assert!(broken_app.active_status_flash().is_some());

        assert!(send_key(
            &mut broken_app,
            ModifiersState::CONTROL,
            key_char("b"),
            None
        ));
        assert!(broken_app.editor_view.sidebar_visible());
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), broken_toml);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sidebar_keyboard_navigation_and_strict_editor_isolation() {
        let base =
            std::env::temp_dir().join(format!("lumen_app_m6_sb_keys_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("alpha_dir")).unwrap();
        let nested_file = base.join("alpha_dir/inner.rs");
        let root_file = base.join("root.rs");
        std::fs::write(&nested_file, "fn inner() {}\n").unwrap();
        std::fs::write(&root_file, "fn root() {}\n").unwrap();

        let mut app = App::new_for_test(Document::open_file(&root_file).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);

        // Focus sidebar with Ctrl+Shift+E.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("e"),
            None
        ));
        assert_eq!(app.focus_target, FocusTarget::SidebarFiles);
        assert_eq!(app.file_tree.selected_row().unwrap().name, "alpha_dir");

        // Typing text, Backspace, Delete, Ctrl+A, F12 while Sidebar is focused MUST NOT mutate or select Editor!
        let before_text = app.active_doc().text();
        assert!(!send_key(&mut app, ModifiersState::empty(), key_char("x"), Some("x")));
        assert!(!send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Backspace),
            None
        ));
        assert!(!send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Delete),
            None
        ));
        assert!(!send_key(&mut app, ModifiersState::CONTROL, key_char("a"), None));
        assert!(!send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::F12),
            None
        ));
        assert_eq!(app.active_doc().text(), before_text);
        assert!(!app.active_doc().has_selection());
        assert_eq!(app.focus_target, FocusTarget::SidebarFiles);

        // ArrowRight expands `alpha_dir`; ArrowDown moves to `inner.rs`; Enter opens it & focuses Editor.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::ArrowRight),
            None
        ));
        assert!(app.file_tree.selected_row().unwrap().is_expanded);
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::ArrowDown),
            None
        ));
        assert_eq!(app.file_tree.selected_row().unwrap().name, "inner.rs");

        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Enter),
            None
        ));
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&nested_file)
        );

        // Focus sidebar again, ArrowLeft jumps to parent `alpha_dir`, ArrowLeft again collapses it, Esc returns to Editor.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("e"),
            None
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::ArrowLeft),
            None
        ));
        assert_eq!(app.file_tree.selected_row().unwrap().name, "alpha_dir");
        assert!(app.file_tree.selected_row().unwrap().is_expanded);
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::ArrowLeft),
            None
        ));
        assert!(!app.file_tree.selected_row().unwrap().is_expanded);
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None
        ));
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // Mouse wheel inside sidebar scrolls file_tree without scrolling editor_view.
        let mut big_lines = String::new();
        for i in 0..80 {
            big_lines.push_str(&format!("line {i}\n"));
        }
        std::fs::write(&root_file, &big_lines).unwrap();
        assert!(app.open_document_path(&root_file, true));
        for i in 0..40 {
            std::fs::write(base.join(format!("z_file_{i:02}.txt")), "").unwrap();
        }
        app.file_tree.refresh();
        app.editor_view
            .resize(1280, 200, 1.0, app.active_doc().len_lines());
        app.handle_cursor_moved(40.0, 60.0);
        assert!(app.handle_mouse_wheel(MouseScrollDelta::LineDelta(0.0, -1.0)));
        assert!(app.file_tree.scroll_offset() > 0);
        assert_eq!(app.editor_view.scroll_y_logical(), 0.0);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn command_palette_zoom_transient_views_tab_settings_quit_and_live_config_reload() {
        let base = std::env::temp_dir().join(format!("lumen_app_m6_cfg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let cfg_path = base.join("config.toml");
        let work_file = base.join("work.rs");
        std::fs::write(&work_file, "fn main() {}\n").unwrap();

        let mut app = App::new_with_config_and_path(
            Document::open_file(&work_file).unwrap(),
            base.clone(),
            LumenConfig::default(),
            None,
            cfg_path.clone(),
        );
        app.editor_view
            .resize(1280, 720, 1.0, app.active_doc().len_lines());
        assert_eq!(app.editor_view.font_size_logical(), 18.0);
        assert_eq!(app.editor_view.line_height_logical(), 26.0);

        // Ctrl+= zooms in, Ctrl+- zooms out, Ctrl+0 resets, WITHOUT mutating self.config!
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("+"),
            None
        ));
        assert_eq!(app.editor_view.font_size_logical(), 19.0);
        assert_eq!(app.config.editor.font_size, 18.0);

        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("-"), None));
        assert_eq!(app.editor_view.font_size_logical(), 18.0);
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("="), None));
        assert_eq!(app.editor_view.font_size_logical(), 19.0);
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("0"), None));
        assert_eq!(app.editor_view.font_size_logical(), 18.0);
        assert_eq!(app.editor_view.line_height_logical(), 26.0);

        // Transient ViewToggleLineNumbers / ViewToggleStatusBar do not mutate self.config.
        app.execute_command(CommandId::ViewToggleLineNumbers);
        assert!(!app.editor_view.show_line_numbers());
        assert!(app.config.editor.show_line_numbers);
        app.execute_command(CommandId::ViewToggleStatusBar);
        assert!(!app.editor_view.show_status_bar());
        assert!(app.config.ui.show_status_bar);

        // Ctrl+Shift+P -> execute `File: Quick Open` cleanly opens Files mode!
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("p"),
            None
        ));
        assert!(app.palette.is_open());
        assert_eq!(app.palette.mode(), PaletteMode::Commands);
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("q"),
            Some("Quick Open")
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Enter),
            None
        ));
        assert!(app.palette.is_open());
        assert_eq!(app.palette.mode(), PaletteMode::Files);

        // Escape closes palette; execute `Edit: Find in File` via Command Palette opens search overlay.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None
        ));
        assert!(!app.palette.is_open());
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("p"),
            None
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("f"),
            Some("Find in File")
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Enter),
            None
        ));
        assert!(!app.palette.is_open());
        assert!(app.search_overlay.is_open());
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None
        ));

        // Config: Open config.toml creates commented defaults and opens it in a tab.
        app.execute_command(CommandId::ConfigOpen);
        assert!(cfg_path.exists());
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&cfg_path)
        );

        // Edit config.toml in-buffer and save via Ctrl+S -> live reloads font_size, tab_size, insert_spaces, accent!
        app.active_doc_mut().select_all();
        app.active_doc_mut().insert_str(
            "[editor]\nfont_size = 22.0\nline_height = 32.0\ntab_size = 2\ninsert_spaces = false\nshow_line_numbers = true\n\n[ui]\nsidebar_visible = true\nsidebar_width = 280.0\nshow_status_bar = true\n\n[theme]\naccent = \"#123456\"\n",
        );
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("s"), None));
        assert!(!app.config_load_had_error);
        assert_eq!(app.editor_view.font_size_logical(), 22.0);
        assert_eq!(app.editor_view.line_height_logical(), 32.0);
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.editor_view.sidebar_width_logical(), 280.0);
        assert_eq!(app.resolved_theme.accent.to_srgb_bytes(), [0x12, 0x34, 0x56]);
        assert_eq!(app.active_status_flash(), Some("Config reloaded"));

        // Tab key respects `insert_spaces = false` on work.rs, then respects `insert_spaces = true, tab_size = 2`.
        assert!(app.open_document_path(&work_file, true));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Tab),
            None
        ));
        assert!(app.active_doc().text().starts_with('\t'));

        app.config.editor.insert_spaces = true;
        app.config.editor.tab_size = 2;
        app.active_doc_mut().set_cursor_line_col(0, 0);
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Tab),
            None
        ));
        assert!(app.active_doc().text().starts_with("  \t"));

        // Writing broken TOML into config.toml and saving via Ctrl+S falls back to defaults without overwriting disk!
        assert!(app.open_document_path(&cfg_path, true));
        let broken_content = "broken = [1, 2\n";
        app.active_doc_mut().select_all();
        app.active_doc_mut().insert_str(broken_content);
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("s"), None));
        assert!(app.config_load_had_error);
        assert_eq!(app.editor_view.font_size_logical(), 18.0);
        assert_eq!(app.resolved_theme.accent.to_srgb_bytes(), [0xF5, 0x9E, 0x0B]);
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), broken_content);
        assert!(app
            .active_status_flash()
            .is_some_and(|m| m.contains("Invalid config.toml")));

        // Ctrl+Q sets quit_requested.
        assert!(!app.quit_requested);
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("q"), None));
        assert!(app.quit_requested);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn background_project_search_debounce_cancellation_toggles_regex_error_and_jump() {
        let base = std::env::temp_dir().join(format!("lumen_app_m7_search_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();

        let alpha = base.join("src/alpha.rs");
        let mut alpha_text = String::new();
        for i in 0..80 {
            if i == 42 {
                alpha_text.push_str("    let needle_token = FooBar(1);\n");
            } else {
                alpha_text.push_str(&format!("    let filler_{i} = {i};\n"));
            }
        }
        std::fs::write(&alpha, &alpha_text).unwrap();

        let mut cfg = LumenConfig::default();
        cfg.search = SearchConfig {
            max_results: 500,
            case_sensitive: false,
            use_regex: false,
        };
        let mut app = App::new_with_config(
            Document::new(),
            base.clone(),
            cfg,
            None,
        );
        app.editor_view.resize(1280, 720, 1.0, 1);
        let ev_rx = app.attach_test_search_worker();

        // Ctrl+Shift+F opens sidebar in Search mode and focuses ProjectSearchInput.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("f"),
            None
        ));
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.sidebar_mode, SidebarMode::Search);
        assert_eq!(app.focus_target, FocusTarget::ProjectSearchInput);

        // Rapid burst typing cancels stale generations via AtomicU64 and debounces to final query.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("f"),
            Some("filler")
        ));
        let stale_gen = app.project_search.generation();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Backspace),
            None
        ));
        // Clear via selecting / backspacing, then type `foobar`.
        app.project_search.clear_query();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("f"),
            Some("foobar")
        ));
        let final_gen = app.project_search.generation();
        assert!(final_gen > stale_gen);
        assert_eq!(app.search_generation.load(Ordering::Acquire), final_gen);

        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert!(!app.project_search.is_searching());
        assert_eq!(app.project_search.total_matches(), 1);
        assert_eq!(app.project_search.status_label(), "1 result in 1 file");

        // Alt+C toggles Aa (case-sensitive) -> lowercase `foobar` no longer matches `FooBar`.
        assert!(send_key(&mut app, ModifiersState::ALT, key_char("c"), None));
        assert!(app.project_search.case_sensitive());
        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert_eq!(app.project_search.total_matches(), 0);
        assert_eq!(app.project_search.status_label(), "No results");

        // Toggle Aa off again and toggle `.*` (regex) on with Alt+R, then type invalid regex `[`.
        assert!(send_key(&mut app, ModifiersState::ALT, key_char("c"), None));
        assert!(!app.project_search.case_sensitive());
        assert!(send_key(&mut app, ModifiersState::ALT, key_char("r"), None));
        assert!(app.project_search.use_regex());
        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert_eq!(app.project_search.total_matches(), 1);

        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("["),
            Some("[")
        ));
        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert!(app.project_search.error().is_some());
        assert!(!app.project_search.is_searching());

        // Fix query back to `FooBar\(` and jump via Enter on results.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Backspace),
            None
        ));
        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert!(app.project_search.error().is_none());
        assert_eq!(app.project_search.total_matches(), 1);

        // ArrowDown from input moves focus to ProjectSearchResults; move to Hit row and press Enter.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::ArrowDown),
            None
        ));
        assert_eq!(app.focus_target, FocusTarget::ProjectSearchResults);
        assert!(matches!(
            app.project_search.rows()[0],
            SearchResultRow::FileHeader { .. }
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::ArrowDown),
            None
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Enter),
            None
        ));

        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&alpha)
        );
        assert_eq!(app.active_doc().line_col().0, 42);
        assert_eq!(app.active_doc().selected_text().as_deref(), Some("FooBar"));
        assert!(app.get_active_scroll_y() > 200.0);

        // Clean shutdown cancels search worker without panic.
        app.shutdown_search_worker();
        assert_eq!(app.search_generation.load(Ordering::Acquire), u64::MAX);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn split_panes_shortcuts_divider_drag_wheel_shared_edits_and_dirty_preservation() {
        let base = std::env::temp_dir().join(format!("lumen_app_m7_split_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let file_a = base.join("shared.rs");
        let file_b = base.join("other.rs");
        let text_a: String = (0..120)
            .map(|i| format!("let line_{i:03} = {i};\n"))
            .collect();
        std::fs::write(&file_a, &text_a).unwrap();
        std::fs::write(&file_b, "fn other() {}\n").unwrap();

        let mut app = App::new_for_test(Document::open_file(&file_a).unwrap(), base.clone());
        app.editor_view
            .resize(1200, 720, 1.0, app.active_doc().len_lines());

        // Ctrl+\ (via physical Backslash) splits vertically and focuses pane 1.
        assert!(send_key_with_physical(
            &mut app,
            ModifiersState::CONTROL,
            key_char("\\"),
            Some(PhysicalKey::Code(KeyCode::Backslash)),
            None
        ));
        assert!(app.layout.is_split());
        assert_eq!(app.layout.active_pane_index(), 1);
        assert_eq!(app.buffers.len(), 1);

        // Ctrl+Shift+\ (even when logical key is `|` on US keyboards) switches to horizontal split.
        assert!(send_key_with_physical(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("|"),
            Some(PhysicalKey::Code(KeyCode::Backslash)),
            None
        ));
        match &app.layout {
            WorkspaceLayoutState::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Horizontal),
            _ => panic!("expected horizontal split"),
        }

        // Switch back to vertical split and drag divider within 0.2..=0.8.
        app.execute_command(CommandId::ViewSplitRight);
        let m = app.current_layout_metrics();
        let div = m.split_divider.expect("vertical divider");
        app.handle_cursor_moved(div.line_rect_px[0] as f64, 200.0);
        assert!(app.handle_left_mouse_press());
        assert!(app.split_dragging);
        // Same integer pixel does not trigger redundant redraw.
        assert!(!app.handle_cursor_moved(div.line_rect_px[0] as f64 + 0.1, 200.0));
        // Far left clamps to 0.2, dragging right updates ratio.
        assert!(app.handle_cursor_moved(50.0, 200.0));
        match &app.layout {
            WorkspaceLayoutState::Split { ratio, .. } => {
                assert!((*ratio - 0.2).abs() < 1e-4);
            }
            _ => panic!("expected split"),
        }
        assert!(app.handle_left_mouse_release());
        assert!(!app.split_dragging);

        // Wheel scroll over inactive pane 0 scrolls pane 0 without stealing active focus (still pane 1).
        let m_after = app.current_layout_metrics();
        let p0 = m_after.panes[0];
        app.handle_cursor_moved(
            (p0.editor[0] + 10.0) as f64,
            (p0.editor_top_y_px + 10.0) as f64,
        );
        assert!(app.handle_mouse_wheel(MouseScrollDelta::LineDelta(0.0, -3.0)));
        assert_eq!(app.layout.active_pane_index(), 1);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        let p0_scroll = app
            .layout
            .pane(0)
            .unwrap()
            .view_states
            .get(&app.layout.active_buffer_id())
            .unwrap()
            .scroll_y;
        assert!(p0_scroll > 0.0);
        assert_eq!(app.get_active_scroll_y(), 0.0);

        // Scroll pane 0 down to line 115 and place cursor near EOF; then delete lines in pane 1.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("1"), None));
        assert_eq!(app.layout.active_pane_index(), 0);
        let shared_id = app.layout.active_buffer_id();
        app.active_doc_mut().set_cursor_line_col(115, 0);
        let pane0_max = app
            .editor_view
            .center_on_line_in_pane(&m_after.panes[0], 115, 120);
        app.set_active_scroll_y(pane0_max);

        // Ctrl+2 switches to pane 1; verify pane 0 state saved, then truncate document in pane 1.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("2"), None));
        assert_eq!(app.layout.active_pane_index(), 1);
        app.active_doc_mut().select_all();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Backspace),
            None
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("x"),
            Some("hi")
        ));
        assert_eq!(app.active_doc().text(), "hi");
        assert!(app.active_doc().is_dirty());

        // Sibling pane 0's cursor, selection, and scroll_y must be safely clamped to the new 1-line doc!
        let sibling_vs = app
            .layout
            .pane(0)
            .unwrap()
            .view_states
            .get(&shared_id)
            .unwrap();
        assert!(sibling_vs.cursor <= 2);
        assert_eq!(sibling_vs.scroll_y, 0.0);

        // Undo in pane 1 restores full text live for both panes.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("z"), None));
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("z"), None));
        assert_eq!(app.active_doc().text(), text_a);
        assert!(!app.active_doc().is_dirty());

        // Open a second dirty untitled buffer in pane 1, then close pane 1 with Ctrl+Alt+W:
        // dirty untitled buffer must be preserved in surviving pane 0!
        app.execute_command(CommandId::FileNewTab);
        let dirty_id = app.layout.active_buffer_id();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("u"),
            Some("unsaved")
        ));
        assert!(app.active_doc().is_dirty());

        // Also open clean file_b in pane 1 so we verify clean unreferenced buffers are dropped.
        assert!(app.open_document_path(&file_b, true));
        let clean_b_id = app.layout.active_buffer_id();

        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::ALT,
            key_char("w"),
            None
        ));
        assert!(!app.layout.is_split());
        assert!(app.buffers.contains(dirty_id));
        assert!(app.layout.active_pane().tabs.contains(&dirty_id));
        assert!(!app.buffers.contains(clean_b_id));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn command_palette_split_search_commands_mouse_switcher_and_config_search_reload() {
        let base = std::env::temp_dir().join(format!("lumen_app_m7_cmd_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let cfg_path = base.join("config.toml");
        let file_a = base.join("one.rs");
        let file_b = base.join("two.rs");
        std::fs::write(&file_a, "alpha_match\nalpha_match\nalpha_match\n").unwrap();
        std::fs::write(&file_b, "beta_only\n").unwrap();

        let mut app = App::new_with_config_and_path(
            Document::open_file(&file_a).unwrap(),
            base.clone(),
            LumenConfig::default(),
            None,
            cfg_path.clone(),
        );
        app.editor_view.resize(1280, 720, 1.0, 3);
        let ev_rx = app.attach_test_search_worker();

        // Command palette executes all 6 new M7 commands cleanly.
        app.execute_command(CommandId::SearchFindInProject);
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.sidebar_mode, SidebarMode::Search);
        assert_eq!(app.focus_target, FocusTarget::ProjectSearchInput);

        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("a"),
            Some("alpha_match")
        ));
        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert_eq!(app.project_search.total_matches(), 3);

        // Reloading config with max_results = 2 updates config and re-runs active search!
        std::fs::write(
            &cfg_path,
            "[ui]\nsidebar_visible = true\n\n[search]\nmax_results = 2\ncase_sensitive = false\nuse_regex = false\n",
        )
        .unwrap();
        app.reload_and_apply_config();
        assert_eq!(app.config.search.max_results, 2);
        app.drain_test_search_events(&ev_rx, Duration::from_secs(3));
        assert_eq!(app.project_search.total_matches(), 2);
        assert!(app.project_search.is_truncated());

        // Sidebar switcher click switches Search -> Files -> Search.
        let m = app.current_layout_metrics();
        let sw = SidebarModeSwitcherLayout::compute(&m, app.sidebar_mode).unwrap();
        app.handle_cursor_moved(
            (sw.files_tab_rect_px[0] + 10.0) as f64,
            (sw.files_tab_rect_px[1] + 10.0) as f64,
        );
        assert!(app.handle_left_mouse_press());
        assert_eq!(app.sidebar_mode, SidebarMode::Files);
        assert_eq!(app.focus_target, FocusTarget::SidebarFiles);

        // Split commands & search_overlay refresh on pane switch.
        app.execute_command(CommandId::ViewSplitRight);
        assert!(app.layout.is_split());
        assert_eq!(app.layout.active_pane_index(), 1);
        assert!(app.open_document_path(&file_b, true));

        app.execute_command(CommandId::EditFindInFile);
        if let SearchOverlayAction::JumpTo(hit) =
            app.search_overlay.handle_text("alpha_match", app.buffers.get(app.layout.active_buffer_id()).unwrap())
        {
            app.jump_to_match(hit);
        }
        assert_eq!(app.search_overlay.matches().len(), 0);

        app.execute_command(CommandId::ViewFocusOtherPane);
        assert_eq!(app.layout.active_pane_index(), 0);
        assert_eq!(app.search_overlay.matches().len(), 3);

        app.execute_command(CommandId::ViewSwitchSplitOrientation);
        match &app.layout {
            WorkspaceLayoutState::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Horizontal),
            _ => panic!("expected horizontal split"),
        }

        // Clicking inactive pane 1 switches focus back to pane 1.
        let m2 = app.current_layout_metrics();
        let p1 = m2.panes[1];
        app.handle_cursor_moved(
            (p1.editor[0] + 15.0) as f64,
            (p1.editor_top_y_px + 10.0) as f64,
        );
        assert!(app.handle_left_mouse_press());
        assert_eq!(app.layout.active_pane_index(), 1);

        app.execute_command(CommandId::ViewCloseSplitPane);
        assert!(!app.layout.is_split());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn horizontal_split_preserves_active_scroll_across_zoom_status_bar_config_and_resize() {
        let base =
            std::env::temp_dir().join(format!("lumen_app_m7_hscroll_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // 20 lines @ 26px line height = 536px total content:
        // Fits easily inside full 720px window (max_scroll == 0.0),
        // but overflows a 0.5 Horizontal split pane (~310px editor height, max_scroll > 200.0).
        let text: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let file = base.join("short_in_full_tall_in_split.rs");
        std::fs::write(&file, &text).unwrap();

        let mut app = App::new_for_test(Document::open_file(&file).unwrap(), base.clone());
        let total_lines = app.active_doc().len_lines();
        app.editor_view.resize(1280, 720, 1.0, total_lines);
        assert_eq!(app.editor_view.max_scroll_logical(total_lines), 0.0);

        // Split horizontally and scroll active pane 1 down.
        app.execute_command(CommandId::ViewSplitDown);
        assert!(app.layout.is_split());
        let pane1_rect = app.active_pane_rect();
        let pane1_max = app.editor_view.max_scroll_logical_for_height(
            app.editor_view.editor_height_logical_for_pane(&pane1_rect),
            total_lines,
        );
        assert!(pane1_max > 150.0);
        app.set_active_scroll_y(150.0);
        assert_eq!(app.get_active_scroll_y(), 150.0);
        // EditorView's internal full-window scroll was clamped to 0.0.
        assert_eq!(app.editor_view.scroll_y_logical(), 0.0);

        // ViewZoomIn, ViewZoomOut, ViewResetFontSize must preserve & clamp split scroll (never snap to 0.0).
        app.execute_command(CommandId::ViewZoomIn);
        assert!(app.get_active_scroll_y() >= 149.0);
        app.execute_command(CommandId::ViewZoomOut);
        assert!(app.get_active_scroll_y() >= 149.0);
        app.execute_command(CommandId::ViewResetFontSize);
        assert!(app.get_active_scroll_y() >= 149.0);

        // ViewToggleStatusBar must preserve split scroll.
        app.execute_command(CommandId::ViewToggleStatusBar);
        assert!(app.get_active_scroll_y() >= 149.0);
        app.execute_command(CommandId::ViewToggleStatusBar);
        assert!(app.get_active_scroll_y() >= 149.0);

        // apply_config_to_view must preserve split scroll.
        app.apply_config_to_view();
        assert!(app.get_active_scroll_y() >= 149.0);

        // Direct editor_view.resize + clamp_all_pane_scrolls must preserve & clamp split scroll.
        app.editor_view.resize(1280, 680, 1.0, total_lines);
        app.clamp_all_pane_scrolls();
        assert!(app.get_active_scroll_y() >= 149.0);

        // Shrinking viewport significantly clamps cleanly to new pane max (still > 0), never NaN or 0.
        app.editor_view.resize(1280, 400, 1.0, total_lines);
        app.clamp_all_pane_scrolls();
        assert!(app.get_active_scroll_y() >= 149.0);

        // Expanding viewport so the half-height pane fits all lines clamps cleanly toward 0.0.
        app.editor_view.resize(1280, 1400, 1.0, total_lines);
        app.clamp_all_pane_scrolls();
        let expanded_max = app.editor_view.max_scroll_logical_for_height(
            app.editor_view
                .editor_height_logical_for_pane(&app.active_pane_rect()),
            total_lines,
        );
        assert_eq!(app.get_active_scroll_y(), expanded_max);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m8_lazy_terminal_startup_clear_noop_and_toggle_isolation() {
        let base = std::env::temp_dir().join(format!("lumen_app_m8_lazy_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        let mut cfg = LumenConfig::default();
        cfg.terminal.auto_start = false;
        let mut app = App::new_with_config(Document::open_file(&file).unwrap(), base.clone(), cfg, None);
        app.editor_view.resize(1280, 720, 1.0, 1);

        assert!(app.terminal_session.is_none());
        assert!(!app.terminal_visible);
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // TerminalClear when unspawned must be a strict no-op (no lazy spawn).
        app.execute_command(CommandId::TerminalClear);
        assert!(app.terminal_session.is_none());
        assert!(!app.terminal_visible);

        // Open search overlay, then toggle terminal via Ctrl+` -> closes search overlay and spawns PTY.
        app.execute_command(CommandId::EditFindInFile);
        assert!(app.search_overlay.is_open());

        assert!(send_key_with_physical(
            &mut app,
            ModifiersState::CONTROL,
            key_char("`"),
            Some(PhysicalKey::Code(KeyCode::Backquote)),
            None
        ));
        assert!(app.terminal_visible);
        assert!(app.terminal_session.is_some());
        assert!(!app.search_overlay.is_open());
        assert_eq!(app.focus_target, FocusTarget::Terminal);

        // EditFindInFile from Terminal focus moves focus back to Editor.
        app.execute_command(CommandId::EditFindInFile);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert!(app.search_overlay.is_open());

        // Toggle terminal closed: session stays alive in background, focus returns to Editor.
        assert!(send_key_with_physical(
            &mut app,
            ModifiersState::CONTROL,
            key_char("`"),
            Some(PhysicalKey::Code(KeyCode::Backquote)),
            None
        ));
        assert!(!app.terminal_visible);
        assert!(app.terminal_session.is_some());
        assert_eq!(app.focus_target, FocusTarget::Editor);

        app.shutdown_terminal();
        assert!(app.terminal_session.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m8_terminal_focus_key_routing_ctrl_shift_c_and_spawn_failure_fallback() {
        let base = std::env::temp_dir().join(format!("lumen_app_m8_keys_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("work.rs");
        std::fs::write(&file, "let x = 1;\n").unwrap();

        // 1. Spawn failure flashes error and never traps focus in Terminal.
        let mut bad_cfg = LumenConfig::default();
        bad_cfg.terminal.shell = "/nonexistent_lumen_shell_binary_m8_test".to_string();
        let mut bad_app = App::new_with_config(
            Document::open_file(&file).unwrap(),
            base.clone(),
            bad_cfg,
            None,
        );
        bad_app.editor_view.resize(1280, 720, 1.0, 1);
        assert!(send_key_with_physical(
            &mut bad_app,
            ModifiersState::CONTROL,
            key_char("`"),
            Some(PhysicalKey::Code(KeyCode::Backquote)),
            None
        ));
        assert!(bad_app.terminal_session.is_none());
        assert!(!bad_app.terminal_visible);
        assert_eq!(bad_app.focus_target, FocusTarget::Editor);
        assert!(
            bad_app
                .active_status_flash()
                .is_some_and(|m| m.contains("Terminal spawn failed"))
        );

        // 2. Active Terminal focus isolates Ctrl+B / Ctrl+S / Ctrl+F / Ctrl+W / Ctrl+P / Ctrl+Shift+C.
        let mut app = App::new_with_config(
            Document::open_file(&file).unwrap(),
            base.clone(),
            LumenConfig::default(),
            None,
        );
        app.editor_view.resize(1280, 720, 1.0, 1);
        assert!(send_key_with_physical(
            &mut app,
            ModifiersState::CONTROL,
            key_char("`"),
            Some(PhysicalKey::Code(KeyCode::Backquote)),
            None
        ));
        assert_eq!(app.effective_focus(), FocusTarget::Terminal);

        // Ctrl+Shift+C with no selection is consumed without sending SIGINT or mutating editor.
        app.terminal_selection.clear();
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("c"),
            None
        ));

        // Editor global shortcuts do NOT trigger while Terminal is focused.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("b"), None));
        assert!(!app.editor_view.sidebar_visible());
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("f"), None));
        assert!(!app.search_overlay.is_open());
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("p"), None));
        assert!(!app.palette.is_open());
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("s"), None));
        assert!(app.active_status_flash().is_none());
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("w"), None));
        assert_eq!(app.buffers.len(), 1);

        // Ctrl+Shift+P still opens Command Palette globally, and closing returns to Terminal.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("p"),
            None
        ));
        assert!(app.palette.is_open());
        assert_eq!(app.effective_focus(), FocusTarget::Palette);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("p"),
            None
        ));
        assert!(!app.palette.is_open());
        assert_eq!(app.effective_focus(), FocusTarget::Terminal);

        // Stale TerminalExited when no session is active is ignored.
        app.shutdown_terminal();
        app.terminal_exit_code = None;
        if let Some(current_exit) = app.terminal_session.as_ref().and_then(|s| s.exit_code()) {
            app.terminal_exit_code = Some(current_exit);
        }
        assert!(app.terminal_exit_code.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m8_terminal_resize_drag_persistence_and_tab_bar_focus_redraw() {
        let base = std::env::temp_dir().join(format!("lumen_app_m8_drag_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("main.rs");
        let cfg_path = base.join("lumen/config.toml");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        let mut app = App::new_with_config_and_path(
            Document::open_file(&file).unwrap(),
            base.clone(),
            LumenConfig::default(),
            None,
            cfg_path.clone(),
        );
        app.editor_view.resize(1280, 720, 1.0, 1);

        // Open terminal via toggle.
        app.execute_command(CommandId::TerminalToggle);
        assert!(app.terminal_visible);
        assert_eq!(app.focus_target, FocusTarget::Terminal);

        // Drag terminal top resize handle upward to increase height, then release to persist.
        let m = app.current_layout_metrics();
        let hx = (m.terminal_resize_handle_rect_px[0] + 20.0) as f64;
        let hy = (m.terminal_resize_handle_rect_px[1] + 2.0) as f64;
        app.handle_cursor_moved(hx, hy);
        assert!(app.handle_left_mouse_press());
        assert!(app.terminal_resizing);

        let target_y = (m.editor_bottom_y_px - 310.0) as f64;
        assert!(app.handle_cursor_moved(hx, target_y));
        assert!((app.config.terminal.height - 310.0).abs() < 1e-3);
        assert!((app.editor_view.terminal_height_logical() - 310.0).abs() < 1e-3);

        assert!(app.handle_left_mouse_release());
        assert!(!app.terminal_resizing);
        let (loaded, warn) = lumen_core::load_config_from_path(&cfg_path);
        assert!(warn.is_none());
        assert!((loaded.terminal.height - 310.0).abs() < 1e-3);

        // Clicking an already-active tab while Terminal is focused switches focus to Editor AND returns true for redraw.
        let m2 = app.current_layout_metrics();
        let tab_layout = TabBarLayout::compute_in_rect(
            &app.buffers
                .tab_infos_for(&app.layout.active_pane().tabs, app.layout.active_pane().active_tab),
            m2.panes[0].tab_bar,
            m2.scale_factor,
        );
        let tab0 = tab_layout.items[0].rect_px;
        let tx = (tab0[0] + tab0[2] * 0.5) as f64;
        let ty = (tab0[1] + tab0[3] * 0.5) as f64;

        assert_eq!(app.focus_target, FocusTarget::Terminal);
        assert!(app.handle_tab_bar_click(tx, ty));
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // Clicking the already-active tab when already Editor-focused returns false.
        assert!(!app.handle_tab_bar_click(tx, ty));

        app.shutdown_terminal();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn m8_git_diff_stale_guards_split_panes_hunk_navigation_and_toggle() {
        let base = std::env::temp_dir().join(format!("lumen_app_m8_git_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_a = base.join("a.rs");
        let file_b = base.join("b.rs");
        std::fs::write(&file_a, "line0\nline1_mod\nline2\nline4_add\n").unwrap();
        std::fs::write(&file_b, "other\n").unwrap();

        let mut app = App::new_for_test(Document::open_file(&file_a).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 4);
        let buf_a = app.layout.active_buffer_id();

        app.request_git_head_for_buffer(buf_a);
        let gen1 = app.git_diffs.get(&buf_a).unwrap().generation;
        app.request_git_head_for_buffer(buf_a);
        let gen2 = app.git_diffs.get(&buf_a).unwrap().generation;
        assert!(gen2 > gen1);

        // Stale generation and mismatched path are rejected.
        assert!(!app.apply_git_head_loaded(
            buf_a,
            file_a.clone(),
            gen1,
            Some("stale\n".into()),
            false
        ));
        assert!(!app.apply_git_head_loaded(
            buf_a,
            file_b.clone(),
            gen2,
            Some("wrong_path\n".into()),
            false
        ));

        // Current generation with matching path succeeds and computes markers.
        assert!(app.apply_git_head_loaded(
            buf_a,
            file_a.clone(),
            gen2,
            Some("line0\nline1\nline2\nline4_add\n".into()),
            false
        ));
        let markers = &app.git_diffs.get(&buf_a).unwrap().markers;
        assert_eq!(markers.modified_count, 1);
        assert_eq!(markers.added_count, 0);
        assert_eq!(markers.deleted_count, 0);
        assert_eq!(
            markers.lines.get(&1),
            Some(&lumen_core::LineDiffKind::Modified)
        );

        // Update baseline so line 3 is also deleted + line 4 added -> test hunk navigation & split pane sharing.
        app.request_git_head_for_buffer(buf_a);
        let gen3 = app.git_diffs.get(&buf_a).unwrap().generation;
        assert!(app.apply_git_head_loaded(
            buf_a,
            file_a.clone(),
            gen3,
            Some("line0\nline1\nline2\n".into()),
            false
        ));
        assert_eq!(
            app.git_diffs.get(&buf_a).unwrap().markers.added_count,
            1
        );

        // Split pane: both panes reference the same buf_a so diff markers match identically.
        app.execute_command(CommandId::ViewSplitRight);
        assert_eq!(app.layout.pane(0).unwrap().active_buffer_id(), buf_a);
        assert_eq!(app.layout.pane(1).unwrap().active_buffer_id(), buf_a);

        // GitNextChange / GitPrevChange navigate hunks and focus Editor.
        app.focus_target = FocusTarget::Terminal;
        app.active_doc_mut().set_cursor_line_col(0, 0);
        app.execute_command(CommandId::GitNextChange);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert_eq!(app.active_doc().line_col().0, 1);
        app.execute_command(CommandId::GitNextChange);
        assert_eq!(app.active_doc().line_col().0, 3);
        app.execute_command(CommandId::GitPrevChange);
        assert_eq!(app.active_doc().line_col().0, 1);

        // Editing updates diff markers in memory immediately.
        app.active_doc_mut().set_cursor_line_col(0, 0);
        app.active_doc_mut().insert_str("edited_");
        app.sync_after_editor_change(true);
        assert_eq!(
            app.git_diffs.get(&buf_a).unwrap().markers.lines.get(&0),
            Some(&lumen_core::LineDiffKind::Modified)
        );

        // GitToggleDiffMarkers flips config and recomputes when re-enabled.
        app.execute_command(CommandId::GitToggleDiffMarkers);
        assert!(!app.config.git.diff_markers);
        app.execute_command(CommandId::GitToggleDiffMarkers);
        assert!(app.config.git.diff_markers);
        assert_eq!(
            app.git_diffs.get(&buf_a).unwrap().markers.lines.get(&0),
            Some(&lumen_core::LineDiffKind::Modified)
        );

        // Closing buffer cleans up git_diffs & git_latest_gen and rejects late GitHeadLoaded.
        app.execute_command(CommandId::ViewCloseSplitPane);
        assert!(app.open_document_path(&file_b, true));
        assert!(app.switch_to_tab(0));
        app.close_active_tab();
        assert!(!app.git_diffs.contains_key(&buf_a));
        assert!(!app.git_latest_gen.lock().unwrap().contains_key(&buf_a));
        assert!(!app.apply_git_head_loaded(
            buf_a,
            file_a.clone(),
            gen3,
            Some("line0\n".into()),
            false
        ));

        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn session_state_roundtrip_restores_split_cursor_scroll_and_skips_missing_files() {
        let base = std::env::temp_dir()
            .join(format!("lumen_app_session_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_a = base.join("a.php");
        let file_b = base.join("b.py");
        let missing = base.join("missing.tsx");
        let lines_a: String = (0..100).map(|i| format!("<?php // a {i}\n")).collect();
        let lines_b: String = (0..100).map(|i| format!("def b_{i}(): pass\n")).collect();
        std::fs::write(&file_a, &lines_a).unwrap();
        std::fs::write(&file_b, &lines_b).unwrap();

        let mut app = App::new_for_test(Document::new(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 100);
        let state = SessionState::new(
            base.clone(),
            SavedLayout::Split {
                axis: SplitAxis::Vertical,
                ratio: 0.35,
                panes: [
                    SavedPane {
                        tabs: vec![file_a.clone(), missing.clone()],
                        active_tab: 0,
                        views: vec![SavedViewState {
                            path: file_a.clone(),
                            line: 3,
                            col: 2,
                            scroll_y: 120.0,
                        }],
                    },
                    SavedPane {
                        tabs: vec![file_b.clone()],
                        active_tab: 0,
                        views: vec![SavedViewState {
                            path: file_b.clone(),
                            line: 4,
                            col: 1,
                            scroll_y: 220.0,
                        }],
                    },
                ],
                active_pane: 1,
            },
            true,
            Some(300.0),
        );
        app.apply_session_state(state.clone());

        assert!(app.layout.is_split());
        assert_eq!(app.layout.active_pane_index(), 1);
        assert!(matches!(
            &app.layout,
            WorkspaceLayoutState::Split { axis: SplitAxis::Vertical, ratio, .. }
                if (ratio - 0.35).abs() < 1e-4
        ));
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.editor_view.sidebar_width_logical(), 300.0);
        assert_eq!(app.active_doc().line_col(), (4, 1));
        assert!(app.get_active_scroll_y() > 0.0);
        let pane0 = app.layout.pane(0).unwrap();
        assert_eq!(pane0.tabs.len(), 1);
        assert_eq!(
            app.buffers.get(pane0.tabs[0]).unwrap().path().unwrap(),
            file_a
        );
        let view0 = pane0.view_states.get(&pane0.tabs[0]).unwrap();
        assert_eq!(view0.scroll_y, 120.0);
        assert_eq!(
            app.active_status_flash(),
            Some("Restored session (skipped 1 missing file(s))")
        );

        // Build session snapshot: keeps split ratio, tabs, views, skips untitled buffers.
        app.new_untitled_tab();
        let built = app.build_session_state(&base);
        match built.layout {
            SavedLayout::Split {
                ratio,
                panes,
                active_pane,
                ..
            } => {
                assert!((ratio - 0.35).abs() < 1e-4);
                assert_eq!(active_pane, 1);
                assert_eq!(panes[0].tabs, vec![file_a.clone()]);
                assert_eq!(panes[1].tabs, vec![file_b.clone()]);
                assert_eq!(panes[0].active_tab, 0);
                assert_eq!(panes[1].active_tab, 0);
                assert_eq!(panes[0].views[0].line, 3);
                assert_eq!(panes[0].views[0].col, 2);
                assert_eq!(panes[0].views[0].scroll_y, 120.0);
                assert_eq!(panes[1].views[0].line, 4);
                assert_eq!(panes[1].views[0].col, 1);
            }
            other => panic!("expected split layout, got {other:?}"),
        }

        // Missing-only session falls back to a clean single untitled buffer.
        let empty_state = SessionState::new(
            base.clone(),
            SavedLayout::Single(SavedPane {
                tabs: vec![missing],
                active_tab: 0,
                views: vec![],
            }),
            false,
            None,
        );
        app.apply_session_state(empty_state);
        assert!(!app.layout.is_split());
        assert_eq!(app.active_doc().file_name(), "untitled");
        assert_eq!(app.active_doc().line_col(), (0, 0));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn completion_accept_text_edit_snippet_fallback_prefix_and_single_undo() {
        let base = std::env::temp_dir().join(format!("lumen_app_comp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let initial = "// Ελληνικά 🦀\nlet x = fo;\n";
        let mut app = App::new_for_test(
            Document::from_text_with_language(initial, Language::Rust),
            base.clone(),
        );
        app.editor_view.resize(1280, 720, 1.0, 4);
        app.active_doc_mut().set_cursor_line_col(1, 10);
        let buf_id = app.layout.active_buffer_id();
        let candidate = CompletionCandidate {
            label: "foo".to_string(),
            filter_text: "foo".to_string(),
            kind_tag: "fn".to_string(),
            kind_group: "function".to_string(),
            detail: "fn foo(arg: i32)".to_string(),
            documentation_preview: String::new(),
            insert_text: "foo(${1:arg})".to_string(),
            is_snippet: true,
            text_edit_range: Some(lumen_lsp::RangeDto {
                start_line: 1,
                start_character: 8,
                end_line: 1,
                end_character: 10,
            }),
        };
        app.completion_popup.open(
            1,
            buf_id,
            0,
            (1, 8),
            vec![candidate],
            false,
            "fo",
        );
        let item = app.completion_popup.selected_item().cloned().unwrap();
        app.accept_completion_item(item);
        assert_eq!(app.active_doc().text(), "// Ελληνικά 🦀\nlet x = foo(arg);\n");
        assert_eq!(app.active_doc().line_col(), (1, 15));
        assert!(!app.completion_popup.is_visible());
        assert!(app.active_doc_mut().undo());
        assert_eq!(app.active_doc().text(), initial);
        assert!(app.active_doc_mut().redo());
        assert_eq!(app.active_doc().text(), "// Ελληνικά 🦀\nlet x = foo(arg);\n");

        // Fallback without textEditRange replaces the word prefix including PHP `$`.
        let mut php_app = App::new_for_test(
            Document::from_text_with_language("$va", Language::Php),
            base.clone(),
        );
        php_app.editor_view.resize(1280, 720, 1.0, 1);
        php_app.active_doc_mut().set_cursor_line_col(0, 3);
        let php_buf = php_app.layout.active_buffer_id();
        let php_candidate = CompletionCandidate {
            label: "$value".to_string(),
            filter_text: "value".to_string(),
            kind_tag: "var".to_string(),
            kind_group: "variable".to_string(),
            detail: String::new(),
            documentation_preview: String::new(),
            insert_text: "$value".to_string(),
            is_snippet: false,
            text_edit_range: None,
        };
        php_app.completion_popup.open(
            2,
            php_buf,
            0,
            (0, 3),
            vec![php_candidate],
            false,
            "va",
        );
        let item = php_app.completion_popup.selected_item().cloned().unwrap();
        php_app.accept_completion_item(item);
        assert_eq!(php_app.active_doc().text(), "$value");
        assert_eq!(php_app.active_doc().line_col(), (0, 6));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn navigation_history_back_forward_restores_cursor_and_skips_missing_files() {
        let base = std::env::temp_dir().join(format!("lumen_app_nav_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_a = base.join("a.rs");
        let file_b = base.join("b.rs");
        let file_c = base.join("c.rs");
        let missing = base.join("deleted.rs");
        let content: String = (0..80).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&file_a, &content).unwrap();
        std::fs::write(&file_b, &content).unwrap();
        std::fs::write(&file_c, &content).unwrap();

        let mut app = App::new_for_test(
            Document::open_file(&file_a).unwrap(),
            base.clone(),
        );
        app.editor_view.resize(1280, 720, 1.0, 80);
        app.active_doc_mut().set_cursor_line_col(2, 1);
        app.record_nav_origin();
        assert!(app.open_document_path(&file_b, true));
        app.active_doc_mut().set_cursor_line_col(5, 2);
        app.record_nav_origin();
        assert!(app.open_document_path(&file_c, true));
        app.active_doc_mut().set_cursor_line_col(7, 3);
        app.nav_history.push(NavLocation {
            path: missing.clone(),
            line: 0,
            col: 0,
            scroll_y: 0.0,
            pane_id: Some(0),
        });

        app.navigate_back();
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&file_b)
        );
        assert_eq!(app.active_doc().line_col(), (5, 2));
        assert!(app
            .active_status_flash()
            .is_some_and(|m| m.contains("Skipped 1 missing")));

        app.navigate_back();
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&file_a)
        );
        assert_eq!(app.active_doc().line_col(), (2, 1));

        app.navigate_forward();
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&file_b)
        );
        assert_eq!(app.active_doc().line_col(), (5, 2));

        app.navigate_forward();
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&file_c)
        );
        assert_eq!(app.active_doc().line_col(), (7, 3));

        // Alt+Left/Right keyboard shortcuts work in editor focus.
        app.active_doc_mut().set_cursor_line_col(9, 0);
        let mut mods = ModifiersState::empty();
        mods |= ModifiersState::ALT;
        app.modifiers = mods;
        assert!(app.handle_key_input(
            ElementState::Pressed,
            &Key::Named(NamedKey::ArrowLeft),
            None
        ));
        assert_eq!(
            normalize_path(app.active_doc().path().unwrap()),
            normalize_path(&file_b)
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn goto_line_palette_preview_restore_commit_and_history() {
        let base = std::env::temp_dir().join(format!("lumen_app_goto_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("main.rs");
        let content: String = (0..100).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&file, &content).unwrap();
        let mut app = App::new_for_test(Document::open_file(&file).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 100);
        assert_eq!(app.active_doc().line_col(), (0, 0));

        // Ctrl+G opens GoToLine palette; typing previews target.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("g"), None));
        assert!(app.palette.is_open());
        assert_eq!(app.palette.mode(), PaletteMode::GoToLine);
        for ch in ["4", "2", ":", "3"] {
            let _ = send_key(&mut app, ModifiersState::empty(), key_char(ch), Some(ch));
        }
        assert_eq!(app.active_doc().line_col(), (41, 2));
        // Esc cancels and restores origin.
        let _ = send_key(&mut app, ModifiersState::empty(), Key::Named(NamedKey::Escape), None);
        assert!(!app.palette.is_open());
        assert_eq!(app.active_doc().line_col(), (0, 0));

        // Ctrl+P + ':' prefix switches palette mode and Enter commits with history.
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("p"), None));
        assert_eq!(app.palette.mode(), PaletteMode::Files);
        let _ = send_key(&mut app, ModifiersState::empty(), key_char(":"), Some(":"));
        assert_eq!(app.palette.mode(), PaletteMode::GoToLine);
        for ch in ["4", "2"] {
            let _ = send_key(&mut app, ModifiersState::empty(), key_char(ch), Some(ch));
        }
        assert_eq!(app.active_doc().line_col(), (41, 0));
        let _ = send_key(&mut app, ModifiersState::empty(), Key::Named(NamedKey::Enter), None);
        assert!(!app.palette.is_open());
        assert_eq!(app.active_doc().line_col(), (41, 0));

        app.navigate_back();
        assert_eq!(app.active_doc().line_col(), (0, 0));
        app.navigate_forward();
        assert_eq!(app.active_doc().line_col(), (41, 0));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_result_validates_applies_open_batch_undo_and_crlf_disk_file() {
        let base = std::env::temp_dir().join(format!("lumen_app_rename_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let open_file = base.join("open.rs");
        let closed_file = base.join("closed.rs");
        let open_initial = "// Ελληνικά 🦀\nlet foo = foo;\n";
        let closed_initial = "line1\r\nlet foo = foo;\r\n";
        std::fs::write(&open_file, open_initial).unwrap();
        std::fs::write(&closed_file, closed_initial).unwrap();

        let mut app = App::new_for_test(Document::open_file(&open_file).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 4);
        let edits = vec![
            Utf16TextEdit::new(1, 4, 1, 7, "bar"),
            Utf16TextEdit::new(1, 10, 1, 13, "bar"),
        ];
        app.rename_generation.store(5, Ordering::Release);
        app.apply_rename_result(
            5,
            "bar".to_string(),
            vec![
                (open_file.clone(), edits.clone()),
                (closed_file.clone(), edits),
            ],
            Vec::new(),
            None,
        );
        assert_eq!(
            app.active_doc().text(),
            "// Ελληνικά 🦀\nlet bar = bar;\n"
        );
        assert!(app.active_doc().is_dirty());
        assert_eq!(
            std::fs::read_to_string(&closed_file).unwrap(),
            "line1\r\nlet bar = bar;\r\n"
        );
        assert!(app
            .active_status_flash()
            .is_some_and(|m| m.contains("Renamed to 'bar'")));
        // Single undo reverts all open-buffer edits.
        assert!(app.active_doc_mut().undo());
        assert_eq!(app.active_doc().text(), open_initial);

        // Unsupported resource ops abort with zero mutations.
        let before_open = app.active_doc().text();
        app.apply_rename_result(
            5,
            "baz".to_string(),
            vec![(open_file.clone(), vec![Utf16TextEdit::new(1, 4, 1, 7, "baz")])],
            vec!["create file:///tmp/new.rs".to_string()],
            None,
        );
        assert_eq!(app.active_doc().text(), before_open);
        assert!(app
            .active_status_flash()
            .is_some_and(|m| m.contains("unsupported")));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn multi_cursor_ctrl_d_typing_undo_and_esc_and_vertical_add() {
        let base = std::env::temp_dir().join(format!("lumen_app_m12_mc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("main.txt");
        std::fs::write(&file, "foo foo foo").unwrap();
        let mut app = App::new_for_test(Document::open_file(&file).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);
        app.active_doc_mut().set_cursor_char(0, false);

        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("d"), None));
        assert_eq!(app.active_doc().selected_text().as_deref(), Some("foo"));
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("d"), None));
        assert_eq!(app.active_doc().selections().len(), 2);
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("d"), None));
        assert_eq!(app.active_doc().selections().len(), 3);

        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("X"),
            Some("X")
        ));
        assert_eq!(app.active_doc().text(), "X X X");
        assert!(send_key(&mut app, ModifiersState::CONTROL, key_char("z"), None));
        assert_eq!(app.active_doc().text(), "foo foo foo");
        assert_eq!(app.active_doc().selections().len(), 3);
        let _ = send_key(&mut app, ModifiersState::empty(), Key::Named(NamedKey::Escape), None);
        assert_eq!(app.active_doc().selections().len(), 1);

        // Ctrl+Alt+Down adds a cursor vertically.
        let multi_file = base.join("multi.txt");
        std::fs::write(&multi_file, "abc\ndef\nghi").unwrap();
        let mut vertical_app =
            App::new_for_test(Document::open_file(&multi_file).unwrap(), base.clone());
        vertical_app.editor_view.resize(1280, 720, 1.0, 3);
        vertical_app.active_doc_mut().set_cursor_line_col(0, 0);
        assert!(send_key(
            &mut vertical_app,
            ModifiersState::CONTROL | ModifiersState::ALT,
            Key::Named(NamedKey::ArrowDown),
            None
        ));
        assert_eq!(vertical_app.active_doc().selections().len(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn format_result_applies_one_undo_step_and_handles_stale_and_timeout_save() {
        let base = std::env::temp_dir().join(format!("lumen_app_m12_fmt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("main.rs");
        std::fs::write(&file, "fn main(){ }").unwrap();
        let mut app = App::new_for_test(Document::open_file(&file).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);
        let buf_id = app.layout.active_buffer_id();
        let original = app.active_doc().text();

        app.formatting_generation.store(7, Ordering::Release);
        let edits = vec![Utf16TextEdit::new(0, 0, 0, 12, "fn main() { }")];
        app.apply_format_result(7, buf_id, 0, false, edits, false, None);
        assert_eq!(app.active_doc().text(), "fn main() { }");
        assert!(app.active_doc_mut().undo());
        assert_eq!(app.active_doc().text(), original);

        // Stale revision skips edits but still saves live text when save_after.
        app.active_doc_mut().set_cursor_char(0, false);
        app.active_doc_mut().insert_str("// live\n");
        let live_text = app.active_doc().text();
        app.formatting_generation.store(8, Ordering::Release);
        let stale_edits = vec![Utf16TextEdit::new(0, 0, 1, 0, "STALE")];
        app.apply_format_result(8, buf_id, 0, true, stale_edits, false, None);
        assert_eq!(app.active_doc().text(), live_text);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), live_text);
        assert!(app
            .active_status_flash()
            .is_some_and(|m| m.contains("format skipped")));

        // Timeout with save_after skips edits and saves current live buffer.
        let rev = app.active_doc().undo_history().revision();
        app.formatting_generation.store(9, Ordering::Release);
        app.apply_format_result(
            9,
            buf_id,
            rev,
            true,
            vec![Utf16TextEdit::new(0, 0, 1, 0, "TIMEOUT")],
            true,
            None,
        );
        assert_eq!(app.active_doc().text(), live_text);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), live_text);
        assert!(app
            .active_status_flash()
            .is_some_and(|m| m.contains("format timed out")));

        let _ = std::fs::remove_dir_all(&base);
    }

}
