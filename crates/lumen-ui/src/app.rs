use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_core::{
    BufferId, BufferManager, CommandId, DEFAULT_MAX_PER_FILE, DiagnosticStore, DiffMarkers,
    Document, FileSearchGroup, FileTree, GitHeadStatus, LumenConfig, MatchSpan, NavLocation,
    NavigationHistory, OutlineSymbol, PaneState, PaneViewState, ProjectStore, SavedLayout,
    SavedPane, SavedTerminalNode, SavedTerminalSession, SavedTerminalSplitAxis, SavedViewState,
    SavedWorkspaceNode, SavedWorkspacePane, SearchOptions, Selection, SessionState, SplitAxis,
    SyntaxHighlighter, TrustStore, Utf16TextEdit, WorkspaceDividerLayout, WorkspaceIndex,
    WorkspaceLeafLayout, WorkspaceSplitNode, apply_utf16_edits_to_str, char_col_to_utf16,
    compute_line_diff_guarded, delete_session, detect_git_branch, load_session, normalize_path,
    parse_hover_markdown, run_project_search_with_progress, save_last_workspace, save_session,
    strip_lsp_snippet, utf16_to_char_col,
};
use lumen_lsp::{
    CodeActionItem, CommandDto, CompletionCandidate, HoverInfo, LspEvent, LspManager,
    LspServerKind, OpenDocument, RangeDto, language_id_for_language, language_id_for_path,
    lsp_types, resolve_lsp_server_config, server_kind_for_language, server_kind_for_path,
};
use lumen_term::TerminalSession;
use lumen_ui::code_action_popup::CodeActionPopupState;
use lumen_ui::completion_popup::{CompletionPopupLayout, CompletionPopupState};
use lumen_ui::confirm_modal::{ConfirmModalState, PendingConfirmAction};
use lumen_ui::drag_overlay::DragOverlayState;
use lumen_ui::editor_view::{
    ChooserLayout, DRAG_AUTOSCROLL_INTERVAL_MS, EditorHScrollbarLayout, EditorScrollbarLayout,
    EditorView, FocusTarget, LayoutMetrics, LspStatus, PaneRect, TOP_PAD_LOGICAL,
    compute_drag_auto_scroll_delta, editor_text_clip_bounds_px, max_scroll_x_logical_for_pane,
};
use lumen_ui::hover_tooltip::{HoverDiagnosticHeader, HoverTooltipLayout, HoverTooltipState};
use lumen_ui::palette::{PaletteAction, PaletteMode, PaletteState};
use lumen_ui::path_input::{PathInputMode, PathInputState};
use lumen_ui::project_search_ui::{
    ProjectSearchAction, ProjectSearchHitTarget, ProjectSearchLayout, ProjectSearchPanelState,
    SidebarMode, SidebarModeSwitcherLayout,
};
use lumen_ui::projects_panel::{ProjectsHitTarget, ProjectsPanelLayout, ProjectsPanelState};
use lumen_ui::rename_popup::{RenamePopupLayout, RenamePopupState};
use lumen_ui::search_overlay::{SearchOverlayAction, SearchOverlayState};
use lumen_ui::sidebar::{SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout};
use lumen_ui::tabs::{TabBarLayout, split_badge_partition};
use lumen_ui::terminal_view::{
    TerminalGridMetrics, TerminalPaneRect, TerminalScrollbarLayout, TerminalSelection,
    TerminalSplitAxis, TerminalSplitNode, find_word_bounds, is_terminal_toggle_shortcut,
    winit_key_to_term_bytes, word_edge,
};
use lumen_ui::theme::ResolvedTheme;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::renderer::{
    ChooserRenderInput, GpuRenderer, PaneRenderInput, RenderOutcome, TerminalRenderInput,
};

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
    DragScrollTick,
    ProjectSearchProgress {
        generation: u64,
        groups: Vec<FileSearchGroup>,
        done: bool,
        truncated: bool,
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
    PathPickerResult {
        mode: PathInputMode,
        path: Option<PathBuf>,
        unavailable: bool,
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
    ScheduleDragScroll {
        delay_ms: u64,
    },
    CancelDragScroll,
}

fn spawn_ui_debounce_worker(sink: SearchEventSink) -> mpsc::Sender<UiDebounceMsg> {
    let (tx, rx) = mpsc::channel::<UiDebounceMsg>();
    let _ = std::thread::Builder::new()
        .name("lumen-ui-debounce".to_string())
        .spawn(move || {
            let mut pending_hover: Option<(Instant, LumenEvent)> = None;
            let mut pending_completion: Option<(Instant, LumenEvent)> = None;
            let mut pending_drag_scroll: Option<Instant> = None;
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
                if pending_drag_scroll
                    .as_ref()
                    .is_some_and(|deadline| *deadline <= now)
                {
                    pending_drag_scroll = None;
                    sink.send(LumenEvent::DragScrollTick);
                }

                let mut next_deadline: Option<Instant> = None;
                for d in [
                    pending_hover.as_ref().map(|(t, _)| *t),
                    pending_completion.as_ref().map(|(t, _)| *t),
                    pending_drag_scroll,
                ]
                .into_iter()
                .flatten()
                {
                    next_deadline = Some(match next_deadline {
                        Some(cur) => cur.min(d),
                        None => d,
                    });
                }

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
                    UiDebounceMsg::ScheduleDragScroll { delay_ms } => {
                        pending_drag_scroll =
                            Some(Instant::now() + Duration::from_millis(delay_ms));
                    }
                    UiDebounceMsg::CancelDragScroll => pending_drag_scroll = None,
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

/// (buffer, pane, line, col) of the hover target under the pointer.
type HoverKey = (BufferId, usize, usize, usize);

/// True when a pointer move landed on the same hover target as before.
fn hover_key_unchanged(last: Option<HoverKey>, new: HoverKey) -> bool {
    last == Some(new)
}

/// Runs a cursor-motion closure; reports whether the selection state changed.
fn selection_changed_by(doc: &mut Document, f: impl FnOnce(&mut Document)) -> bool {
    let before = doc.selections().to_vec();
    f(doc);
    doc.selections() != before.as_slice()
}

#[allow(dead_code, clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
enum LspEventAction {
    Ignored,
    Redraw,
    InitializedOpenCurrent,
    JumpToDefinition(lumen_lsp::LocationTarget),
    NoDefinitionFound,
    SurfaceError(String),
    CompletionResult {
        request_id: u64,
        items: Vec<CompletionCandidate>,
        is_incomplete: bool,
    },
    HoverResult {
        request_id: u64,
        info: Option<HoverInfo>,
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
                    None => LspEventAction::NoDefinitionFound,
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
                LspEventAction::SurfaceError(format!(
                    "LSP error: {message} (Ctrl+Shift+L to restart)"
                ))
            }
            LspEvent::Exited { clean, .. } => {
                if !matches!(state.status, LspStatus::Off) {
                    state.status = LspStatus::Error;
                }
                if !clean {
                    LspEventAction::SurfaceError(
                        "LSP server exited unexpectedly (Ctrl+Shift+L to restart)".to_string(),
                    )
                } else {
                    LspEventAction::Redraw
                }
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
    pub bench_exit_after_frame: bool,
    pub bench_log: Option<PathBuf>,
    pub startup_instant: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TerminalScrollbarDrag {
    pane_id: u64,
    is_workspace: bool,
    thumb_grab_offset_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct EditorScrollbarDrag {
    pane_id: u64,
    thumb_grab_offset_px: f32,
}

pub struct TerminalPaneState {
    id: u64,
    session: TerminalSession,
    selection: TerminalSelection,
    exit_code: Option<Option<u32>>,
    last_click_time: Option<Instant>,
    last_click_cell: Option<(u16, u16)>,
    click_count: u8,
    press_cell: Option<(u16, u16)>,
    drag_moved: bool,
}

impl TerminalPaneState {
    fn new(id: u64, session: TerminalSession) -> Self {
        Self {
            id,
            session,
            selection: TerminalSelection::new(),
            exit_code: None,
            last_click_time: None,
            last_click_cell: None,
            click_count: 0,
            press_cell: None,
            drag_moved: false,
        }
    }
}

enum WorkspacePaneKind {
    Chooser {
        selected_index: usize,
        hovered_index: Option<usize>,
    },
    Code(PaneState),
    Terminal(TerminalPaneState),
}

pub struct App {
    buffers: BufferManager,
    workspace_tree: WorkspaceSplitNode,
    workspace_panes: HashMap<u64, WorkspacePaneKind>,
    workspace_focused_pane_id: u64,
    workspace_next_pane_id: u64,
    last_active_code_pane_id: Option<u64>,
    split_drag_path: Option<(Vec<bool>, SplitAxis, [f32; 4])>,
    active_scroll_y: f32,
    last_synced_editor_scroll: f32,
    editor_view: EditorView,
    highlighter: SyntaxHighlighter,
    workspace_index: WorkspaceIndex,
    file_tree: FileTree,
    sidebar_mode: SidebarMode,
    project_search: ProjectSearchPanelState,
    project_store: ProjectStore,
    projects_panel: ProjectsPanelState,
    search_tx: Option<mpsc::Sender<SearchRequest>>,
    search_generation: Arc<AtomicU64>,
    palette: PaletteState,
    search_overlay: SearchOverlayState,
    drag_overlay: DragOverlayState,
    confirm_modal: Option<ConfirmModalState>,
    path_input: Option<PathInputState>,
    focus_target: FocusTarget,
    global_config: LumenConfig,
    config: LumenConfig,
    config_load_had_error: bool,
    trust_store: TrustStore,
    workspace_trusted: bool,
    has_workspace_config: bool,
    restricted_workspace_keys: Vec<String>,
    resolved_theme: ResolvedTheme,
    theme_preview_backup: Option<ResolvedTheme>,
    keymap: lumen_core::Keymap,
    keymap_warnings: Vec<lumen_core::KeymapWarning>,
    status_flash: Option<StatusFlash>,
    sidebar_resizing: bool,
    split_dragging: bool,
    last_divider_pos_px: Option<i32>,
    quit_requested: bool,
    #[cfg(test)]
    config_path_override: Option<PathBuf>,
    #[cfg(test)]
    trust_store_path_override: Option<PathBuf>,
    git_branch: Option<String>,
    cursor_pos_px: Option<(f64, f64)>,
    mouse_dragging: bool,
    drag_scroll_active: bool,
    last_click_time: Option<Instant>,
    last_click_char: Option<usize>,
    last_click_pane: Option<usize>,
    last_click_count: u8,
    last_cursor_icon: winit::window::CursorIcon,
    clipboard: Option<arboard::Clipboard>,
    lsp_manager: LspManager,
    lsp_ui: LspUiState,
    completion_popup: CompletionPopupState,
    hover_tooltip: HoverTooltipState,
    rename_popup: RenamePopupState,
    code_action_popup: CodeActionPopupState,
    completion_generation: Arc<AtomicU64>,
    hover_generation: Arc<AtomicU64>,
    last_hover_target: Option<HoverKey>,
    last_window_title: std::cell::RefCell<String>,
    clipboard_init: bool,
    rename_generation: Arc<AtomicU64>,
    symbols_generation: Arc<AtomicU64>,
    code_actions_generation: Arc<AtomicU64>,
    code_action_resolve_generation: Arc<AtomicU64>,
    formatting_generation: Arc<AtomicU64>,
    ui_debounce_tx: Option<mpsc::Sender<UiDebounceMsg>>,
    active_completion_request: Option<PendingCompletionRequest>,
    active_hover_request: Option<PendingHoverRequest>,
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
    terminal_panes: Vec<TerminalPaneState>,
    terminal_split_tree: Option<TerminalSplitNode>,
    terminal_focused_pane_id: Option<u64>,
    terminal_next_pane_id: u64,
    terminal_pane_fullscreen: bool,
    window_fullscreen: bool,
    terminal_visible: bool,
    terminal_resizing: bool,
    terminal_split_drag: Option<(Vec<bool>, TerminalSplitAxis, [f32; 4])>,
    last_terminal_divider_pos_px: Option<i32>,
    terminal_selecting: bool,
    terminal_scrollbar_drag: Option<TerminalScrollbarDrag>,
    editor_scrollbar_drag: Option<EditorScrollbarDrag>,
    editor_scrollbar_hover_pane: Option<u64>,
    editor_hscrollbar_drag: Option<EditorScrollbarDrag>,
    editor_hscrollbar_hover_pane: Option<u64>,
    editor_scroll_x_by_pane: HashMap<u64, f32>,
    terminal_scroll_pixel_accum: f32,
    terminal_wakeup_pending: Arc<AtomicBool>,
    terminal_cell_w_logical: Option<f32>,
    git_diffs: HashMap<BufferId, BufferGitDiffState>,
    next_git_generation: u64,
    git_latest_gen: Arc<Mutex<HashMap<BufferId, u64>>>,
    git_tx: Option<mpsc::Sender<GitDiffRequest>>,
    modifiers: ModifiersState,
    renderer: Option<GpuRenderer>,
    recovery_redraws: u8,
    bench_exit_after_frame: bool,
    bench_log: Option<PathBuf>,
    startup_instant: Instant,
    bench_frame_reported: bool,
}

fn winit_key_to_chord(
    logical_key: &Key,
    physical_key: Option<PhysicalKey>,
    mods: ModifiersState,
) -> Option<lumen_core::KeyChord> {
    use lumen_core::{KeyChord, KeyToken};

    let token = match logical_key {
        Key::Character(s) => {
            let mut chars = s.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            match ch {
                ' ' => KeyToken::Space,
                'A'..='Z' => KeyToken::Char(ch.to_ascii_lowercase()),
                'a'..='z'
                | '0'..='9'
                | '`'
                | '\\'
                | '.'
                | '='
                | '-'
                | '/'
                | ','
                | ';'
                | '\''
                | '['
                | ']' => KeyToken::Char(ch),
                '+' | '|' | '~' | '>' | '_' => match physical_key {
                    Some(PhysicalKey::Code(KeyCode::Equal)) => KeyToken::Char('='),
                    Some(PhysicalKey::Code(KeyCode::Backslash)) => KeyToken::Char('\\'),
                    Some(PhysicalKey::Code(KeyCode::Backquote)) => KeyToken::Char('`'),
                    Some(PhysicalKey::Code(KeyCode::Period)) => KeyToken::Char('.'),
                    Some(PhysicalKey::Code(KeyCode::Minus)) => KeyToken::Char('-'),
                    _ => return None,
                },
                _ => match physical_key {
                    Some(PhysicalKey::Code(KeyCode::Backquote)) => KeyToken::Char('`'),
                    Some(PhysicalKey::Code(KeyCode::Backslash)) => KeyToken::Char('\\'),
                    Some(PhysicalKey::Code(KeyCode::Period)) => KeyToken::Char('.'),
                    Some(PhysicalKey::Code(KeyCode::Equal)) => KeyToken::Char('='),
                    Some(PhysicalKey::Code(KeyCode::Minus)) => KeyToken::Char('-'),
                    _ => return None,
                },
            }
        }
        Key::Named(NamedKey::Space) => KeyToken::Space,
        Key::Named(NamedKey::Enter) => KeyToken::Enter,
        Key::Named(NamedKey::Tab) => KeyToken::Tab,
        Key::Named(NamedKey::Backspace) => KeyToken::Backspace,
        Key::Named(NamedKey::Delete) => KeyToken::Delete,
        Key::Named(NamedKey::Escape) => KeyToken::Escape,
        Key::Named(NamedKey::ArrowUp) => KeyToken::Up,
        Key::Named(NamedKey::ArrowDown) => KeyToken::Down,
        Key::Named(NamedKey::ArrowLeft) => KeyToken::Left,
        Key::Named(NamedKey::ArrowRight) => KeyToken::Right,
        Key::Named(NamedKey::Home) => KeyToken::Home,
        Key::Named(NamedKey::End) => KeyToken::End,
        Key::Named(NamedKey::PageUp) => KeyToken::PageUp,
        Key::Named(NamedKey::PageDown) => KeyToken::PageDown,
        Key::Named(NamedKey::F1) => KeyToken::F(1),
        Key::Named(NamedKey::F2) => KeyToken::F(2),
        Key::Named(NamedKey::F3) => KeyToken::F(3),
        Key::Named(NamedKey::F4) => KeyToken::F(4),
        Key::Named(NamedKey::F5) => KeyToken::F(5),
        Key::Named(NamedKey::F6) => KeyToken::F(6),
        Key::Named(NamedKey::F7) => KeyToken::F(7),
        Key::Named(NamedKey::F8) => KeyToken::F(8),
        Key::Named(NamedKey::F9) => KeyToken::F(9),
        Key::Named(NamedKey::F10) => KeyToken::F(10),
        Key::Named(NamedKey::F11) => KeyToken::F(11),
        Key::Named(NamedKey::F12) => KeyToken::F(12),
        _ => return None,
    };

    Some(KeyChord {
        ctrl: mods.control_key(),
        shift: mods.shift_key(),
        alt: mods.alt_key(),
        super_key: mods.super_key(),
        key: token,
    })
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
        let (mut global_config, global_only_warning) = lumen_core::load_config();
        global_config.sanitize();
        let (trust_store, trust_warning) = TrustStore::load();
        let workspace_trusted = trust_store.is_trusted(&workspace_root);
        let merged = lumen_core::load_merged_config(Some(&workspace_root), workspace_trusted);
        let mut config = merged.config;
        config.sanitize();
        let warning = merged
            .global_warning
            .clone()
            .or(global_only_warning)
            .or(merged.workspace_warning.clone())
            .or(trust_warning);
        let config_load_had_error = merged.global_warning.is_some();
        let has_workspace_config = merged.has_workspace_config;
        let restricted_workspace_keys = merged.restricted_keys;
        let buffers = BufferManager::from_document(doc);
        let initial_id = buffers.buffer_ids()[0];
        let launched_with_empty_untitled = !options.explicit_file_launch
            && options.extra_files.is_empty()
            && buffers
                .get(initial_id)
                .is_some_and(|d| d.path().is_none() && d.len_chars() == 0);
        let workspace_tree = WorkspaceSplitNode::Leaf(1);
        let mut workspace_panes = HashMap::new();
        workspace_panes.insert(1, WorkspacePaneKind::Code(PaneState::new(1, initial_id)));
        let git_branch = detect_branch_for_doc_or_root(
            buffers.get(initial_id).and_then(Document::path),
            &workspace_root,
        );
        let file_tree = FileTree::new(&workspace_root);
        let (resolved_theme, theme_warnings) =
            ResolvedTheme::from_config_with_warnings(&config.theme);
        let (keymap, keymap_warnings) = lumen_core::load_keybindings();
        let project_search =
            ProjectSearchPanelState::new(config.search.case_sensitive, config.search.use_regex);
        let (project_store, _projects_warning) = ProjectStore::load();
        let projects_panel = ProjectsPanelState::new();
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
            workspace_tree,
            workspace_panes,
            workspace_focused_pane_id: 1,
            workspace_next_pane_id: 2,
            last_active_code_pane_id: Some(1),
            split_drag_path: None,
            active_scroll_y: 0.0,
            last_synced_editor_scroll: 0.0,
            editor_view: EditorView::default(),
            highlighter: SyntaxHighlighter::new(),
            workspace_index: WorkspaceIndex::new(workspace_root),
            file_tree,
            sidebar_mode: SidebarMode::Files,
            project_search,
            project_store,
            projects_panel,
            search_tx,
            search_generation,
            palette: PaletteState::new(),
            search_overlay: SearchOverlayState::new(),
            drag_overlay: DragOverlayState::new(),
            confirm_modal: None,
            path_input: None,
            focus_target: FocusTarget::Editor,
            global_config,
            config,
            config_load_had_error,
            trust_store,
            workspace_trusted,
            has_workspace_config,
            restricted_workspace_keys,
            resolved_theme,
            theme_preview_backup: None,
            keymap,
            keymap_warnings,
            status_flash: None,
            sidebar_resizing: false,
            split_dragging: false,
            last_divider_pos_px: None,
            quit_requested: false,
            #[cfg(test)]
            config_path_override: None,
            #[cfg(test)]
            trust_store_path_override: None,
            git_branch,
            cursor_pos_px: None,
            mouse_dragging: false,
            drag_scroll_active: false,
            last_click_time: None,
            last_click_char: None,
            last_click_pane: None,
            last_click_count: 0,
            last_cursor_icon: winit::window::CursorIcon::Default,
            clipboard: None,
            lsp_manager,
            lsp_ui: LspUiState::new(),
            completion_popup: CompletionPopupState::new(),
            hover_tooltip: HoverTooltipState::new(),
            rename_popup: RenamePopupState::new(),
            code_action_popup: CodeActionPopupState::new(),
            completion_generation: Arc::new(AtomicU64::new(0)),
            hover_generation: Arc::new(AtomicU64::new(0)),
            last_hover_target: None,
            last_window_title: std::cell::RefCell::new(String::new()),
            clipboard_init: false,
            rename_generation: Arc::new(AtomicU64::new(0)),
            symbols_generation: Arc::new(AtomicU64::new(0)),
            code_actions_generation: Arc::new(AtomicU64::new(0)),
            code_action_resolve_generation: Arc::new(AtomicU64::new(0)),
            formatting_generation: Arc::new(AtomicU64::new(0)),
            ui_debounce_tx,
            active_completion_request: None,
            active_hover_request: None,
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
            session_disabled: options.no_session || options.bench_exit_after_frame,
            event_sink: Some(event_sink),
            terminal_panes: Vec::new(),
            terminal_split_tree: None,
            terminal_focused_pane_id: None,
            terminal_next_pane_id: 1,
            terminal_pane_fullscreen: false,
            window_fullscreen: false,
            terminal_visible: false,
            terminal_resizing: false,
            terminal_split_drag: None,
            last_terminal_divider_pos_px: None,
            terminal_selecting: false,
            terminal_scrollbar_drag: None,
            editor_scrollbar_drag: None,
            editor_scrollbar_hover_pane: None,
            editor_hscrollbar_drag: None,
            editor_hscrollbar_hover_pane: None,
            editor_scroll_x_by_pane: HashMap::new(),
            terminal_scroll_pixel_accum: 0.0,
            terminal_wakeup_pending: Arc::new(AtomicBool::new(false)),
            terminal_cell_w_logical: None,
            git_diffs: HashMap::new(),
            next_git_generation: 0,
            git_latest_gen,
            git_tx,
            modifiers: ModifiersState::empty(),
            renderer: None,
            recovery_redraws: 0,
            bench_exit_after_frame: options.bench_exit_after_frame,
            bench_log: options.bench_log.clone(),
            startup_instant: options.startup_instant.unwrap_or_else(Instant::now),
            bench_frame_reported: false,
        };
        app.apply_config_to_view();
        app.request_git_head_for_buffer(initial_id);
        if let Some(w) = warning {
            app.set_status_flash(w, Duration::from_secs(6));
        } else if let Some(tw) = theme_warnings.first() {
            app.set_status_flash(tw.clone(), Duration::from_secs(6));
        } else if !app.keymap_warnings.is_empty() {
            let count = app.keymap_warnings.len();
            let first = app.keymap_warnings[0].to_string();
            let msg = if count == 1 {
                format!("Keybindings: {first}")
            } else {
                format!("Keybindings ({count} warnings): {first}")
            };
            app.set_status_flash(msg, Duration::from_secs(6));
        }
        if !app.session_disabled
            && !options.explicit_file_launch
            && options.extra_files.is_empty()
            && app.config.session.restore_on_startup
        {
            app.restore_session();
        }
        if launched_with_empty_untitled && app.is_default_empty_untitled_pane() {
            app.show_initial_chooser();
        }
        for extra in &options.extra_files {
            app.open_document_path(extra, true);
        }
        app.auto_start_lsp_for_active_language();
        if app.config.terminal.auto_start {
            app.ensure_terminal_spawned();
        }
        if !app.restricted_workspace_keys.is_empty() {
            let count = app.restricted_workspace_keys.len();
            app.set_status_flash(
                format!(
                    "Untrusted workspace: ignored {count} restricted setting(s) in .lumen/config.toml"
                ),
                Duration::from_secs(6),
            );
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
        for mut pane in self.terminal_panes.drain(..) {
            pane.session.kill();
        }
        self.terminal_split_tree = None;
        self.terminal_focused_pane_id = None;
        self.terminal_pane_fullscreen = false;
        self.terminal_selecting = false;
        self.terminal_scrollbar_drag = None;
        self.terminal_resizing = false;
    }

    fn terminal_pane_layouts(&self) -> (Vec<TerminalPaneRect>, Vec<[f32; 4]>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        if !self.terminal_visible {
            return (panes, dividers);
        }
        let metrics = self.current_layout_metrics();
        let top_y = metrics.terminal_header_rect_px[1];
        let total_h = metrics.terminal_header_rect_px[3] + metrics.terminal_body_rect_px[3];
        let container = [
            metrics.terminal_rect_px[0],
            top_y,
            metrics.terminal_rect_px[2],
            total_h.max(0.0),
        ];
        let header_h = metrics.terminal_header_rect_px[3];

        if self.terminal_pane_fullscreen
            && let Some(focused_id) = self.terminal_focused_pane_id
        {
            panes.push(TerminalPaneRect {
                pane_id: focused_id,
                pane_rect_px: container,
                header_rect_px: [container[0], container[1], container[2], header_h],
                body_rect_px: [
                    container[0],
                    container[1] + header_h,
                    container[2],
                    (container[3] - header_h).max(0.0),
                ],
            });
            return (panes, dividers);
        }

        if let Some(ref tree) = self.terminal_split_tree {
            tree.layout(container, header_h, &mut panes, &mut dividers);
        }
        (panes, dividers)
    }

    fn terminal_pane_by_id(&self, id: u64) -> Option<&TerminalPaneState> {
        self.terminal_panes.iter().find(|p| p.id == id)
    }

    fn terminal_pane_by_id_mut(&mut self, id: u64) -> Option<&mut TerminalPaneState> {
        self.terminal_panes.iter_mut().find(|p| p.id == id)
    }

    #[allow(dead_code)]
    fn focused_terminal_pane(&self) -> Option<&TerminalPaneState> {
        let id = self.terminal_focused_pane_id?;
        self.terminal_pane_by_id(id)
    }

    fn focused_terminal_pane_mut(&mut self) -> Option<&mut TerminalPaneState> {
        let id = self.terminal_focused_pane_id?;
        self.terminal_pane_by_id_mut(id)
    }

    fn terminal_grid_for_body(&self, body_rect_px: [f32; 4]) -> TerminalGridMetrics {
        let metrics = self.current_layout_metrics();
        TerminalGridMetrics::compute(
            body_rect_px,
            self.config.terminal.font_size,
            self.config.terminal.line_height,
            self.terminal_cell_w_logical,
            metrics.scale_factor,
        )
    }

    fn terminal_grid_for_pane(&self, pane_id: u64) -> TerminalGridMetrics {
        let (layouts, _) = self.terminal_pane_layouts();
        if let Some(layout) = layouts.into_iter().find(|l| l.pane_id == pane_id) {
            return self.terminal_grid_for_body(layout.body_rect_px);
        }
        self.current_terminal_grid_metrics()
    }

    fn current_terminal_grid_metrics(&self) -> TerminalGridMetrics {
        let metrics = self.current_layout_metrics();
        self.terminal_grid_for_body(metrics.terminal_body_rect_px)
    }

    fn sync_terminal_pty_size(&mut self) {
        if !self.terminal_visible {
            return;
        }
        let (layouts, _) = self.terminal_pane_layouts();
        for layout in layouts {
            let grid = self.terminal_grid_for_body(layout.body_rect_px);
            if grid.body_rect_px[2] > 0.0
                && grid.body_rect_px[3] > 0.0
                && let Some(pane) = self.terminal_pane_by_id(layout.pane_id)
            {
                let _ = pane.session.resize(grid.rows, grid.cols);
            }
        }
    }

    fn spawn_terminal_session(&mut self, rows: u16, cols: u16) -> Result<TerminalSession, String> {
        let wakeup_pending = Arc::clone(&self.terminal_wakeup_pending);
        let dirty_sink = self.event_sink.clone();
        let exit_sink = self.event_sink.clone();
        let configured_shell = self.config.terminal.shell.clone();
        let effective_shell = if lumen_term::is_gui_terminal_emulator(&configured_shell) {
            let name = lumen_term::shell_display_name(&configured_shell);
            self.set_error_flash(
                format!(
                    "'{name}' is a GUI terminal emulator, not a CLI shell; using system default shell instead"
                ),
                Duration::from_secs(6),
            );
            String::new()
        } else {
            configured_shell
        };

        let session = TerminalSession::spawn(
            &effective_shell,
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
        )?;
        session.set_palette(self.resolved_theme.terminal_palette());
        Ok(session)
    }

    fn ensure_terminal_spawned(&mut self) -> bool {
        if !self.terminal_panes.is_empty() {
            if self.terminal_focused_pane_id.is_none() {
                self.terminal_focused_pane_id = self.terminal_panes.first().map(|p| p.id);
            }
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

        match self.spawn_terminal_session(rows, cols) {
            Ok(session) => {
                let id = self.terminal_next_pane_id;
                self.terminal_next_pane_id += 1;
                self.terminal_panes
                    .push(TerminalPaneState::new(id, session));
                self.terminal_split_tree = Some(TerminalSplitNode::Leaf(id));
                self.terminal_focused_pane_id = Some(id);
                self.terminal_pane_fullscreen = false;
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

    fn split_terminal_pane(&mut self, axis: TerminalSplitAxis) {
        self.palette.close();
        self.search_overlay.close();
        if !self.terminal_visible {
            self.terminal_visible = true;
            self.editor_view
                .set_terminal(true, self.config.terminal.height);
            self.clamp_all_pane_scrolls();
        }
        if self.terminal_panes.is_empty() && !self.ensure_terminal_spawned() {
            return;
        }
        let target_id = self
            .terminal_focused_pane_id
            .unwrap_or(self.terminal_panes[0].id);
        let new_id = self.terminal_next_pane_id;
        self.terminal_next_pane_id += 1;
        match self.spawn_terminal_session(24, 80) {
            Ok(session) => {
                self.terminal_panes
                    .push(TerminalPaneState::new(new_id, session));
                if let Some(ref mut tree) = self.terminal_split_tree {
                    if !tree.split_leaf(target_id, axis, new_id) {
                        *tree = TerminalSplitNode::Split {
                            axis,
                            ratio: 0.5,
                            first: Box::new(tree.clone()),
                            second: Box::new(TerminalSplitNode::Leaf(new_id)),
                        };
                    }
                } else {
                    self.terminal_split_tree = Some(TerminalSplitNode::Leaf(new_id));
                }
                self.terminal_pane_fullscreen = false;
                self.terminal_focused_pane_id = Some(new_id);
                self.focus_target = FocusTarget::Terminal;
                self.sync_terminal_pty_size();
                self.terminal_wakeup_pending.store(false, Ordering::Release);
            }
            Err(err) => {
                self.set_status_flash(
                    format!("Terminal split failed: {err}"),
                    Duration::from_secs(5),
                );
            }
        }
    }

    fn close_focused_terminal_pane(&mut self) {
        if self.terminal_panes.len() <= 1 {
            self.shutdown_terminal();
            self.terminal_visible = false;
            self.editor_view
                .set_terminal(false, self.config.terminal.height);
            self.clamp_all_pane_scrolls();
            if self.focus_target == FocusTarget::Terminal {
                self.focus_target = FocusTarget::Editor;
            }
            return;
        }
        let Some(target_id) = self.terminal_focused_pane_id else {
            return;
        };
        let mut order = Vec::new();
        if let Some(ref tree) = self.terminal_split_tree {
            tree.leaf_ids(&mut order);
        }
        let pos = order.iter().position(|&id| id == target_id).unwrap_or(0);
        if let Some(ref mut tree) = self.terminal_split_tree {
            tree.remove_leaf(target_id);
        }
        if let Some(idx) = self.terminal_panes.iter().position(|p| p.id == target_id) {
            let mut removed = self.terminal_panes.remove(idx);
            removed.session.kill();
        }
        let mut remaining = Vec::new();
        if let Some(ref tree) = self.terminal_split_tree {
            tree.leaf_ids(&mut remaining);
        }
        self.terminal_focused_pane_id = remaining
            .get(pos.min(remaining.len().saturating_sub(1)))
            .copied()
            .or_else(|| self.terminal_panes.first().map(|p| p.id));
        if self.terminal_panes.len() <= 1 {
            self.terminal_pane_fullscreen = false;
        }
        self.terminal_selecting = false;
        self.terminal_scrollbar_drag = None;
        self.sync_terminal_pty_size();
    }

    fn focus_terminal_pane_offset(&mut self, delta: isize) {
        let mut order = Vec::new();
        if let Some(ref tree) = self.terminal_split_tree {
            tree.leaf_ids(&mut order);
        }
        if order.len() <= 1 {
            return;
        }
        let cur = self
            .terminal_focused_pane_id
            .and_then(|id| order.iter().position(|&x| x == id))
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(order.len() as isize) as usize;
        self.terminal_focused_pane_id = Some(order[next]);
        self.terminal_pane_fullscreen = false;
        self.focus_target = FocusTarget::Terminal;
    }

    fn focus_terminal_pane_number(&mut self, one_based: usize) -> bool {
        let mut order = Vec::new();
        if let Some(ref tree) = self.terminal_split_tree {
            tree.leaf_ids(&mut order);
        }
        if let Some(&id) = order.get(one_based.saturating_sub(1)) {
            self.terminal_focused_pane_id = Some(id);
            self.terminal_pane_fullscreen = false;
            self.focus_target = FocusTarget::Terminal;
            return true;
        }
        false
    }

    fn zoom_terminal_font(&mut self, delta: f32) {
        let default_fs = 14.0_f32;
        let default_lh = 20.0_f32;
        let (new_fs, new_lh) = if delta == 0.0 {
            (default_fs, default_lh)
        } else {
            let fs = (self.config.terminal.font_size + delta).clamp(8.0, 48.0);
            let lh = (fs * (default_lh / default_fs)).round().clamp(10.0, 72.0);
            (fs, lh)
        };
        if (self.config.terminal.font_size - new_fs).abs() > f32::EPSILON {
            self.config.terminal.font_size = new_fs;
            self.config.terminal.line_height = new_lh;
            self.terminal_cell_w_logical = None;
            self.persist_config_if_safe();
            self.sync_terminal_pty_size();
        }
    }

    fn active_terminal_pane_mut(&mut self) -> Option<&mut TerminalPaneState> {
        if self.effective_focus() == FocusTarget::WorkspaceTerminal {
            self.focused_workspace_terminal_mut()
        } else {
            self.focused_terminal_pane_mut()
        }
    }

    fn paste_into_focused_terminal(&mut self) {
        if let Some(pasted) = self.clipboard_get_text()
            && let Some(pane) = self.active_terminal_pane_mut()
        {
            let mode = pane.session.input_modes();
            let bytes = lumen_term::encode_paste(&pasted, mode.bracketed_paste);
            let _ = pane.session.write_bytes(&bytes);
            pane.session.reset_scrollback();
            pane.selection.clear();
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
            compute_line_diff_guarded(state.head_text.as_deref(), &doc.text(), state.is_untracked)
        } else {
            DiffMarkers::default()
        };
        true
    }

    fn recompute_git_diff_in_memory(&mut self, buffer_id: BufferId) {
        self.recompute_git_diff_with_text(buffer_id, None);
    }

    fn recompute_git_diff_with_text(&mut self, buffer_id: BufferId, text: Option<&str>) {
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
        let owned;
        let current: &str = match text {
            Some(t) => t,
            None => {
                owned = doc.text();
                &owned
            }
        };
        state.markers =
            compute_line_diff_guarded(state.head_text.as_deref(), current, state.is_untracked);
    }

    /// Drops per-buffer transient state that would otherwise outlive the buffer.
    fn on_buffer_closed(&mut self, buffer_id: BufferId) {
        if self.palette_symbols_buffer == Some(buffer_id) {
            self.palette_symbols_buffer = None;
            self.palette.set_symbols(Vec::new());
        }
        if self
            .pending_formatting
            .as_ref()
            .is_some_and(|p| p.buffer_id == buffer_id)
        {
            self.cancel_pending_formatting();
        }
        if self.last_hover_target.is_some_and(|k| k.0 == buffer_id) {
            self.last_hover_target = None;
        }
    }

    fn remove_git_diff_state(&mut self, buffer_id: BufferId) {
        self.git_diffs.remove(&buffer_id);
        if let Ok(mut guard) = self.git_latest_gen.lock() {
            guard.remove(&buffer_id);
        }
    }

    fn workspace_is_split(&self) -> bool {
        self.workspace_tree.is_split()
    }

    fn workspace_leaf_ids(&self) -> Vec<u64> {
        let mut ids = Vec::new();
        self.workspace_tree.leaf_ids(&mut ids);
        ids
    }

    fn workspace_layout_computed(&self) -> (Vec<WorkspaceLeafLayout>, Vec<WorkspaceDividerLayout>) {
        let mut leaves = Vec::new();
        let mut dividers = Vec::new();
        let area = self.editor_view.workspace_area_rect();
        let scale = self.editor_view.scale_factor_f32();
        self.workspace_tree
            .layout(area, scale, &mut leaves, &mut dividers);
        (leaves, dividers)
    }

    fn active_code_pane_id(&self) -> Option<u64> {
        if matches!(
            self.workspace_panes.get(&self.workspace_focused_pane_id),
            Some(WorkspacePaneKind::Code(_))
        ) {
            return Some(self.workspace_focused_pane_id);
        }
        if let Some(last_id) = self.last_active_code_pane_id
            && matches!(
                self.workspace_panes.get(&last_id),
                Some(WorkspacePaneKind::Code(_))
            )
        {
            return Some(last_id);
        }
        self.workspace_leaf_ids().into_iter().find(|id| {
            matches!(
                self.workspace_panes.get(id),
                Some(WorkspacePaneKind::Code(_))
            )
        })
    }

    fn active_code_pane(&self) -> Option<&PaneState> {
        let id = self.active_code_pane_id()?;
        match self.workspace_panes.get(&id) {
            Some(WorkspacePaneKind::Code(pane)) => Some(pane),
            _ => None,
        }
    }

    fn active_code_pane_mut(&mut self) -> Option<&mut PaneState> {
        let id = self.active_code_pane_id()?;
        match self.workspace_panes.get_mut(&id) {
            Some(WorkspacePaneKind::Code(pane)) => Some(pane),
            _ => None,
        }
    }

    fn active_buffer_id(&self) -> BufferId {
        self.active_code_pane()
            .map(PaneState::active_buffer_id)
            .unwrap_or_else(|| self.buffers.buffer_ids()[0])
    }

    fn is_buffer_open_anywhere(&self, id: BufferId) -> bool {
        self.workspace_panes.values().any(|kind| match kind {
            WorkspacePaneKind::Code(pane) => pane.tabs.contains(&id),
            _ => false,
        })
    }

    fn clamp_all_code_pane_views(&mut self, buffer_id: BufferId) {
        let Some(doc) = self.buffers.get(buffer_id) else {
            return;
        };
        for kind in self.workspace_panes.values_mut() {
            if let WorkspacePaneKind::Code(pane) = kind
                && let Some(view) = pane.view_states.get_mut(&buffer_id)
            {
                let len = doc.len_chars();
                view.cursor = view.cursor.min(len);
                view.selection_anchor = view.selection_anchor.map(|a| a.min(len));
                for sel in &mut view.selections {
                    sel.anchor = sel.anchor.min(len);
                    sel.head = sel.head.min(len);
                }
                if !view.selections.is_empty() {
                    view.primary_index = view.primary_index.min(view.selections.len() - 1);
                }
                if !view.scroll_y.is_finite() || view.scroll_y < 0.0 {
                    view.scroll_y = 0.0;
                }
            }
        }
    }

    fn code_pane_rect_for_id(&self, pane_id: u64) -> Option<PaneRect> {
        let (leaves, _) = self.workspace_layout_computed();
        let leaf = leaves.iter().find(|l| l.pane_id == pane_id)?;
        let lines = match self.workspace_panes.get(&pane_id) {
            Some(WorkspacePaneKind::Code(pane)) => self
                .buffers
                .get(pane.active_buffer_id())
                .map_or(1, Document::len_lines),
            _ => 1,
        };
        let tab_bar_override = if !self.workspace_is_split() {
            let base = self.editor_view.metrics(1);
            Some([0.0, 0.0, base.screen_w_px, base.tab_bar_h_px])
        } else {
            None
        };
        Some(
            self.editor_view
                .build_pane_rect(leaf.rect_px, lines, tab_bar_override),
        )
    }

    #[allow(dead_code)]
    fn focused_workspace_terminal(&self) -> Option<&TerminalPaneState> {
        match self.workspace_panes.get(&self.workspace_focused_pane_id) {
            Some(WorkspacePaneKind::Terminal(pane)) => Some(pane),
            _ => None,
        }
    }

    fn focused_workspace_terminal_mut(&mut self) -> Option<&mut TerminalPaneState> {
        match self
            .workspace_panes
            .get_mut(&self.workspace_focused_pane_id)
        {
            Some(WorkspacePaneKind::Terminal(pane)) => Some(pane),
            _ => None,
        }
    }

    fn active_doc(&self) -> &Document {
        self.buffers
            .get(self.active_buffer_id())
            .expect("active buffer must exist")
    }

    fn active_doc_mut(&mut self) -> &mut Document {
        let id = self.active_buffer_id();
        self.buffers.get_mut(id).expect("active buffer must exist")
    }

    fn current_layout_metrics(&self) -> LayoutMetrics {
        let lines = self.active_doc().len_lines();
        if let WorkspaceSplitNode::Split {
            axis,
            ratio,
            first,
            second,
        } = &self.workspace_tree
            && let (WorkspaceSplitNode::Leaf(id0), WorkspaceSplitNode::Leaf(id1)) =
                (first.as_ref(), second.as_ref())
        {
            let l0 = match self.workspace_panes.get(id0) {
                Some(WorkspacePaneKind::Code(p)) => self
                    .buffers
                    .get(p.active_buffer_id())
                    .map_or(1, Document::len_lines),
                _ => 1,
            };
            let l1 = match self.workspace_panes.get(id1) {
                Some(WorkspacePaneKind::Code(p)) => self
                    .buffers
                    .get(p.active_buffer_id())
                    .map_or(1, Document::len_lines),
                _ => 1,
            };
            let active_idx = if self.workspace_focused_pane_id == *id1 {
                1
            } else {
                0
            };
            return self
                .editor_view
                .metrics_for_panes(Some((*axis, *ratio, active_idx)), [l0, l1]);
        }
        self.editor_view.metrics_for_panes(None, [lines, lines])
    }

    fn active_pane_rect(&self) -> PaneRect {
        if let Some(id) = self.active_code_pane_id()
            && let Some(rect) = self.code_pane_rect_for_id(id)
        {
            return rect;
        }
        let metrics = self.current_layout_metrics();
        metrics.panes[metrics.active_pane_index.min(1)]
    }

    fn get_active_scroll_y(&self) -> f32 {
        if self.workspace_is_split() {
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

        let active_code_id = self.active_code_pane_id();
        let (leaves, _) = self.workspace_layout_computed();
        let tab_bar_override = if !self.workspace_is_split() {
            let base = self.editor_view.metrics(1);
            Some([0.0, 0.0, base.screen_w_px, base.tab_bar_h_px])
        } else {
            None
        };
        for leaf in leaves {
            if Some(leaf.pane_id) == active_code_id {
                continue;
            }
            let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get_mut(&leaf.pane_id)
            else {
                continue;
            };
            let active_lines = self
                .buffers
                .get(pane.active_buffer_id())
                .map_or(1, Document::len_lines);
            let pane_rect =
                self.editor_view
                    .build_pane_rect(leaf.rect_px, active_lines, tab_bar_override);
            let pane_h = self.editor_view.editor_height_logical_for_pane(&pane_rect);
            for (&buf_id, view_state) in pane.view_states.iter_mut() {
                let total_lines = self.buffers.get(buf_id).map_or(1, Document::len_lines);
                let max_scroll = self
                    .editor_view
                    .max_scroll_logical_for_height(pane_h, total_lines);
                if !view_state.scroll_y.is_finite() || view_state.scroll_y < 0.0 {
                    view_state.scroll_y = 0.0;
                } else {
                    view_state.scroll_y = view_state.scroll_y.min(max_scroll);
                }
            }
        }
    }

    fn save_active_pane_view_state(&mut self) {
        let Some(active_id) = self.active_code_pane_id() else {
            return;
        };
        let scroll_y = self.get_active_scroll_y();
        if let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get_mut(&active_id) {
            let active_buf = pane.active_buffer_id();
            if let Some(doc) = self.buffers.get(active_buf) {
                pane.save_view_state(active_buf, doc, scroll_y);
            }
        }
    }

    fn restore_active_pane_view_state(&mut self) {
        let Some(active_id) = self.active_code_pane_id() else {
            return;
        };
        let saved_scroll = {
            let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get(&active_id) else {
                return;
            };
            let active_buf = pane.active_buffer_id();
            let Some(doc) = self.buffers.get_mut(active_buf) else {
                return;
            };
            pane.restore_view_state(active_buf, doc)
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

    fn effective_keybindings_path(&self) -> Option<PathBuf> {
        self.effective_config_path()
            .map(|p| lumen_core::resolve_keybindings_path_for_config(&p))
    }

    fn apply_resolved_theme(&mut self, theme: ResolvedTheme) {
        self.resolved_theme = theme;
        let palette = self.resolved_theme.terminal_palette();
        for pane in &self.terminal_panes {
            pane.session.set_palette(palette);
        }
        for kind in self.workspace_panes.values() {
            if let WorkspacePaneKind::Terminal(pane) = kind {
                pane.session.set_palette(palette);
            }
        }
    }

    fn reload_and_apply_keybindings(&mut self) {
        let (keymap, warnings) = match self.effective_keybindings_path() {
            Some(path) => lumen_core::load_keybindings_from_path(&path),
            None => (lumen_core::Keymap::default_keymap(), Vec::new()),
        };
        self.keymap = keymap;
        self.keymap_warnings = warnings;
        if self.keymap_warnings.is_empty() {
            self.set_status_flash("Keybindings reloaded", Duration::from_secs(3));
        } else {
            let count = self.keymap_warnings.len();
            let first = self.keymap_warnings[0].to_string();
            let msg = if count == 1 {
                format!("Keybindings: {first}")
            } else {
                format!("Keybindings ({count} warnings): {first}")
            };
            self.set_error_flash(msg, Duration::from_secs(6));
        }
    }

    fn active_key_context(&self) -> lumen_core::KeyContext {
        if self.palette.is_open() {
            return lumen_core::KeyContext::Palette;
        }
        if self.search_overlay.is_open() {
            return lumen_core::KeyContext::Search;
        }
        match self.effective_focus() {
            FocusTarget::Terminal | FocusTarget::WorkspaceTerminal => {
                lumen_core::KeyContext::Terminal
            }
            FocusTarget::SidebarFiles
            | FocusTarget::SidebarProjects
            | FocusTarget::ProjectSearchResults => lumen_core::KeyContext::Sidebar,
            FocusTarget::ProjectSearchInput | FocusTarget::Search => lumen_core::KeyContext::Search,
            FocusTarget::Palette => lumen_core::KeyContext::Palette,
            FocusTarget::Editor | FocusTarget::PaneChooser => lumen_core::KeyContext::Editor,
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
    fn test_active_pane(&self) -> &PaneState {
        self.active_code_pane().expect("active code pane")
    }

    #[cfg(test)]
    fn test_active_pane_mut(&mut self) -> &mut PaneState {
        self.active_code_pane_mut().expect("active code pane")
    }

    #[cfg(test)]
    fn test_active_pane_index(&self) -> usize {
        self.workspace_leaf_ids()
            .iter()
            .position(|&id| id == self.workspace_focused_pane_id)
            .unwrap_or(0)
    }

    #[cfg(test)]
    fn test_pane(&self, idx: usize) -> Option<&PaneState> {
        let id = self.workspace_leaf_ids().get(idx).copied()?;
        match self.workspace_panes.get(&id) {
            Some(WorkspacePaneKind::Code(p)) => Some(p),
            _ => None,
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

    fn projects_visible_rows(&self) -> usize {
        let metrics = self.current_layout_metrics();
        let content_top_y = self.sidebar_content_top_y_px(&metrics);
        ProjectsPanelLayout::max_visible_rows_below_y(&metrics, content_top_y)
    }

    fn clamp_file_tree_scroll(&mut self) {
        let vis = self.sidebar_visible_rows();
        self.file_tree.clamp_scroll(vis);
    }

    fn clamp_project_search_scroll(&mut self) {
        let vis = self.project_search_visible_rows();
        self.project_search.clamp_scroll(vis);
    }

    fn clamp_projects_scroll(&mut self) {
        let vis = self.projects_visible_rows();
        self.projects_panel
            .clamp_to_len(self.project_store.len(), vis);
    }

    fn clamp_sidebar_scroll(&mut self) {
        match self.sidebar_mode {
            SidebarMode::Files => self.clamp_file_tree_scroll(),
            SidebarMode::Search => self.clamp_project_search_scroll(),
            SidebarMode::Projects => self.clamp_projects_scroll(),
        }
    }

    fn prompt_save_current_project(&mut self) {
        let workspace_root = self.file_tree.root().to_path_buf();
        let default_name = self
            .project_store
            .find_by_path(&workspace_root)
            .map(|p| p.name.clone())
            .or_else(|| {
                workspace_root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        self.palette.close();
        self.search_overlay.close();
        self.dismiss_lsp_popups();
        self.path_input = Some(PathInputState::new(
            PathInputMode::SaveProject {
                workspace_root: workspace_root.clone(),
            },
            default_name,
            workspace_root,
        ));
        self.request_redraw();
    }

    fn delete_saved_project(&mut self, index: usize) {
        if let Some(removed) = self.project_store.remove_at(index) {
            if let Err(err) = self.project_store.save() {
                self.set_error_flash(
                    format!("Failed to save projects: {err}"),
                    Duration::from_secs(5),
                );
            } else {
                self.set_status_flash(
                    format!("Removed project '{}'", removed.name),
                    Duration::from_secs(3),
                );
            }
            self.clamp_projects_scroll();
            self.request_redraw();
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
        self.editor_view.set_word_wrap(self.config.editor.word_wrap);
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
                    | FocusTarget::SidebarProjects
                    | FocusTarget::ProjectSearchInput
                    | FocusTarget::ProjectSearchResults
            )
        {
            self.focus_target = FocusTarget::Editor;
        }
        let (theme, _theme_warnings) = ResolvedTheme::from_config_with_warnings(&self.config.theme);
        self.apply_resolved_theme(theme);
        self.clamp_sidebar_scroll();
        self.clamp_all_pane_scrolls_with_active(saved_scroll);
        self.sync_terminal_pty_size();
    }

    fn effective_trust_store_path(&self) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(ref override_path) = self.trust_store_path_override {
            return Some(override_path.clone());
        }
        lumen_core::trusted_workspaces_path()
    }

    fn effective_workspace_config_path(&self) -> PathBuf {
        lumen_core::workspace_config_path(self.workspace_index.root())
    }

    fn sync_runtime_fields_to_global(&mut self) {
        self.global_config.editor.font_size = self.config.editor.font_size;
        self.global_config.editor.line_height = self.config.editor.line_height;
        self.global_config.editor.show_line_numbers = self.config.editor.show_line_numbers;
        self.global_config.editor.format_on_save = self.config.editor.format_on_save;
        self.global_config.ui.sidebar_visible = self.config.ui.sidebar_visible;
        self.global_config.ui.sidebar_width = self.config.ui.sidebar_width;
        self.global_config.ui.show_status_bar = self.config.ui.show_status_bar;
        self.global_config.theme.preset = self.config.theme.preset.clone();
        self.global_config.terminal.height = self.config.terminal.height;
        self.global_config.git.diff_markers = self.config.git.diff_markers;
    }

    fn persist_config_if_safe(&mut self) {
        if self.config_load_had_error {
            return;
        }
        self.sync_runtime_fields_to_global();
        let Some(path) = self.effective_config_path() else {
            return;
        };
        if let Err(err) = lumen_core::save_config_to_path(&self.global_config, &path) {
            self.set_status_flash(format!("Config save failed: {err}"), Duration::from_secs(5));
        }
    }

    fn reload_and_apply_config(&mut self) {
        let global_path = self.effective_config_path();
        let ws_root = self.workspace_index.root().to_path_buf();
        self.workspace_trusted = self.trust_store.is_trusted(&ws_root);
        let merged = lumen_core::load_merged_config_from_paths(
            global_path.as_deref(),
            Some(&ws_root),
            self.workspace_trusted,
        );
        let (mut global_cfg, _) = match global_path.as_deref() {
            Some(path) => lumen_core::load_config_from_path(path),
            None => (LumenConfig::default(), None),
        };
        global_cfg.sanitize();
        let mut cfg = merged.config;
        cfg.sanitize();
        self.config_load_had_error = merged.global_warning.is_some();
        self.global_config = global_cfg;
        self.config = cfg;
        self.has_workspace_config = merged.has_workspace_config;
        self.restricted_workspace_keys = merged.restricted_keys;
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
        let (theme, theme_warnings) = ResolvedTheme::from_config_with_warnings(&self.config.theme);
        self.apply_resolved_theme(theme);
        if let Some(w) = merged.global_warning {
            self.set_error_flash(w, Duration::from_secs(6));
        } else if let Some(ww) = merged.workspace_warning {
            self.set_error_flash(ww, Duration::from_secs(6));
        } else if let Some(tw) = theme_warnings.first() {
            self.set_status_flash(tw.clone(), Duration::from_secs(6));
        } else if !self.restricted_workspace_keys.is_empty() {
            let count = self.restricted_workspace_keys.len();
            self.set_status_flash(
                format!("Config reloaded (untrusted: ignored {count} restricted workspace key(s))"),
                Duration::from_secs(6),
            );
        } else {
            self.set_status_flash("Config reloaded", Duration::from_secs(3));
        }
    }

    fn set_workspace_trust(&mut self, trusted: bool) {
        let ws_root = self.workspace_index.root().to_path_buf();
        if trusted {
            self.trust_store.trust(&ws_root);
        } else {
            self.trust_store.untrust(&ws_root);
        }
        self.workspace_trusted = self.trust_store.is_trusted(&ws_root);
        if let Some(path) = self.effective_trust_store_path()
            && let Err(err) = self.trust_store.save_to_path(&path)
        {
            self.set_error_flash(
                format!("Failed to save trust store: {err}"),
                Duration::from_secs(5),
            );
            return;
        }
        self.reload_and_apply_config();
        let label = if trusted {
            "Workspace trusted"
        } else {
            "Workspace untrusted"
        };
        if self.status_flash.is_none() || !self.status_flash.as_ref().is_some_and(|f| f.is_error) {
            self.set_status_flash(label, Duration::from_secs(4));
        }
    }

    fn dirty_buffer_ids(&self) -> Vec<BufferId> {
        self.buffers
            .buffer_ids()
            .iter()
            .copied()
            .filter(|id| self.buffers.get(*id).is_some_and(Document::is_dirty))
            .collect()
    }

    fn dirty_buffer_labels(&self, ids: &[BufferId]) -> Vec<String> {
        ids.iter()
            .filter_map(|id| self.buffers.get(*id).map(|doc| doc.file_name().to_string()))
            .collect()
    }

    fn request_quit(&mut self) -> bool {
        let dirty_ids = self.dirty_buffer_ids();
        if dirty_ids.is_empty() {
            self.confirm_modal = None;
            self.quit_requested = true;
            return true;
        }
        let labels = self.dirty_buffer_labels(&dirty_ids);
        self.confirm_modal = Some(ConfirmModalState::new(
            PendingConfirmAction::Quit,
            format!("Save {} unsaved file(s) before quitting?", dirty_ids.len()),
            labels,
        ));
        self.request_redraw();
        false
    }

    fn request_close_active_tab(&mut self) {
        let Some(active_id_pane) = self.active_code_pane_id() else {
            return;
        };
        let active_id = self.active_buffer_id();
        let is_dirty = self.buffers.get(active_id).is_some_and(Document::is_dirty);
        let open_in_other_pane = self.workspace_panes.iter().any(|(&pid, kind)| {
            pid != active_id_pane
                && matches!(kind, WorkspacePaneKind::Code(p) if p.tabs.contains(&active_id))
        });
        if !is_dirty || open_in_other_pane {
            self.close_active_tab();
            return;
        }
        let name = self
            .buffers
            .get(active_id)
            .map(|d| d.file_name().to_string())
            .unwrap_or_else(|| "Untitled".to_string());
        self.confirm_modal = Some(ConfirmModalState::new(
            PendingConfirmAction::CloseTab(active_id),
            format!("Save changes to '{name}' before closing?"),
            vec![name],
        ));
        self.request_redraw();
    }

    fn request_switch_workspace(&mut self, new_root: PathBuf) {
        if !new_root.is_dir() {
            self.set_error_flash(
                format!("Not a directory: {}", new_root.display()),
                Duration::from_secs(5),
            );
            return;
        }
        let dirty_ids = self.dirty_buffer_ids();
        if dirty_ids.is_empty() {
            self.switch_workspace_now(new_root);
            return;
        }
        let labels = self.dirty_buffer_labels(&dirty_ids);
        let folder_name = new_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("folder");
        self.confirm_modal = Some(ConfirmModalState::new(
            PendingConfirmAction::SwitchWorkspace(new_root.clone()),
            format!(
                "Save {} unsaved file(s) before opening '{folder_name}'?",
                dirty_ids.len()
            ),
            labels,
        ));
        self.request_redraw();
    }

    fn switch_workspace_now(&mut self, new_root: PathBuf) {
        self.save_session_if_enabled();
        self.dismiss_lsp_popups();
        self.palette.close();
        self.search_overlay.close();
        self.confirm_modal = None;
        self.shutdown_lsp();
        self.shutdown_terminal();
        for kind in self.workspace_panes.values_mut() {
            if let WorkspacePaneKind::Terminal(pane) = kind {
                pane.session.kill();
            }
        }
        self.terminal_visible = false;
        self.git_diffs.clear();
        self.buffers = BufferManager::from_document(Document::new());
        let initial_id = self.buffers.buffer_ids()[0];
        self.workspace_tree = WorkspaceSplitNode::Leaf(1);
        self.workspace_panes.clear();
        self.workspace_panes
            .insert(1, WorkspacePaneKind::Code(PaneState::new(1, initial_id)));
        self.workspace_focused_pane_id = 1;
        self.workspace_next_pane_id = 2;
        self.last_active_code_pane_id = Some(1);
        self.split_drag_path = None;
        self.active_scroll_y = 0.0;
        self.last_synced_editor_scroll = 0.0;
        self.workspace_index = WorkspaceIndex::new(new_root.clone());
        self.file_tree = FileTree::new(&new_root);
        self.git_branch = detect_branch_for_doc_or_root(None, &new_root);
        self.reload_and_apply_config();
        self.save_last_workspace_if_enabled();
        if !self.session_disabled && self.config.session.restore_on_startup {
            self.restore_session();
        }
        if self.is_default_empty_untitled_pane() {
            self.show_initial_chooser();
        } else {
            self.focus_target = match self.workspace_panes.get(&self.workspace_focused_pane_id) {
                Some(WorkspacePaneKind::Chooser { .. }) => FocusTarget::PaneChooser,
                Some(WorkspacePaneKind::Terminal(_)) => FocusTarget::WorkspaceTerminal,
                _ => FocusTarget::Editor,
            };
        }
        self.update_window_title();
        let folder_name = new_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_else(|| new_root.to_str().unwrap_or("workspace"));
        let trust_label = if self.workspace_trusted {
            "trusted"
        } else {
            "untrusted"
        };
        if self.restricted_workspace_keys.is_empty() {
            self.set_status_flash(
                format!("Opened workspace '{folder_name}' ({trust_label})"),
                Duration::from_secs(4),
            );
        }
        self.request_redraw();
    }

    fn handle_dropped_paths(&mut self, paths: Vec<PathBuf>) {
        self.drag_overlay.clear();
        if paths.is_empty() {
            return;
        }
        let mut folders = Vec::new();
        let mut files = Vec::new();
        for p in paths {
            if p.is_dir() {
                folders.push(p);
            } else if p.is_file() {
                files.push(p);
            }
        }
        if let Some(folder) = folders.into_iter().next() {
            self.request_switch_workspace(folder);
            return;
        }
        let mut opened = 0usize;
        for file in files {
            if self.open_document_path(&file, true) {
                opened += 1;
            }
        }
        if opened > 0 {
            self.focus_target = FocusTarget::Editor;
            self.request_redraw();
        }
    }

    fn open_save_as_input(
        &mut self,
        buffer_id: BufferId,
        close_after_save: bool,
        quit_after_save: bool,
        switch_workspace_after: Option<PathBuf>,
    ) {
        let mode = PathInputMode::SaveAs {
            buffer_id,
            close_after_save,
            quit_after_save,
            switch_workspace_after,
        };
        let initial_path = self
            .buffers
            .get(buffer_id)
            .and_then(Document::path)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.workspace_index.root().join("untitled.txt"));
        if let Some(sink) = self.event_sink.clone() {
            std::thread::spawn(move || {
                let (path, unavailable) =
                    match pick_save_file_dialog(&initial_path, "Save As", true) {
                        Ok(path) => (path, false),
                        Err(()) => (None, true),
                    };
                sink.send(LumenEvent::PathPickerResult {
                    mode,
                    path,
                    unavailable,
                });
            });
            return;
        }
        self.open_path_inline_fallback(mode);
    }

    fn open_folder_input(&mut self) {
        self.open_folder_picker(false);
    }

    fn open_add_folder_input(&mut self) {
        self.open_folder_picker(true);
    }

    fn open_folder_picker(&mut self, add_to_workspace: bool) {
        let mode = if add_to_workspace {
            PathInputMode::AddFolder
        } else {
            PathInputMode::OpenFolder
        };
        let base_dir = self.workspace_index.root().to_path_buf();
        if let Some(sink) = self.event_sink.clone() {
            let start_dir = base_dir.clone();
            std::thread::spawn(move || {
                let (path, unavailable) = match pick_folder_dialog(&start_dir) {
                    Ok(path) => (path, false),
                    Err(()) => (None, true),
                };
                sink.send(LumenEvent::PathPickerResult {
                    mode,
                    path,
                    unavailable,
                });
            });
            return;
        }
        self.open_path_inline_fallback(mode);
    }

    fn open_new_folder_inline_input(&mut self) {
        let base_dir = self
            .file_tree
            .selected_row()
            .map(|row| {
                if row.is_dir {
                    row.path.clone()
                } else {
                    row.path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| self.workspace_index.root().to_path_buf())
                }
            })
            .unwrap_or_else(|| self.workspace_index.root().to_path_buf());
        if let Some(sink) = self.event_sink.clone() {
            let start_path = base_dir.join("new-folder");
            std::thread::spawn(move || {
                let (path, unavailable) =
                    match pick_save_file_dialog(&start_path, "New Folder", false) {
                        Ok(path) => (path, false),
                        Err(()) => (None, true),
                    };
                sink.send(LumenEvent::PathPickerResult {
                    mode: PathInputMode::NewFolder,
                    path,
                    unavailable,
                });
            });
            return;
        }
        self.path_input = Some(PathInputState::new(
            PathInputMode::NewFolder,
            String::new(),
            base_dir,
        ));
        self.request_redraw();
    }

    fn open_terminal_shell_input(&mut self) {
        self.palette.close();
        self.search_overlay.close();
        if let Some(sink) = self.event_sink.clone() {
            let current = self.config.terminal.shell.trim();
            let start_path = if !current.is_empty() {
                PathBuf::from(current)
            } else {
                PathBuf::from("/usr/bin/")
            };
            std::thread::spawn(move || {
                let (path, unavailable) =
                    match pick_open_file_dialog(&start_path, "Select Terminal Shell") {
                        Ok(path) => (path, false),
                        Err(()) => (None, true),
                    };
                sink.send(LumenEvent::PathPickerResult {
                    mode: PathInputMode::TerminalShell,
                    path,
                    unavailable,
                });
            });
            return;
        }
        self.open_path_inline_fallback(PathInputMode::TerminalShell);
    }

    fn open_path_inline_fallback(&mut self, mode: PathInputMode) {
        let base_dir = self.workspace_index.root().to_path_buf();
        let initial = match &mode {
            PathInputMode::SaveAs { buffer_id, .. } => self
                .buffers
                .get(*buffer_id)
                .and_then(Document::path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            PathInputMode::OpenFolder | PathInputMode::AddFolder => {
                base_dir.to_string_lossy().into_owned()
            }
            PathInputMode::NewFolder => String::new(),
            PathInputMode::TerminalShell => self.config.terminal.shell.clone(),
            PathInputMode::SaveProject { workspace_root } => self
                .project_store
                .find_by_path(workspace_root)
                .map(|p| p.name.clone())
                .or_else(|| {
                    workspace_root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_default(),
        };
        self.path_input = Some(PathInputState::new(mode, initial, base_dir));
        self.request_redraw();
    }

    fn add_workspace_folder(&mut self, folder: PathBuf) {
        if self.file_tree.add_root(&folder) {
            let folder_name = folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("folder");
            self.config.ui.sidebar_visible = true;
            self.apply_config_to_view();
            self.save_session_if_enabled();
            self.set_status_flash(
                format!("Added folder '{folder_name}' to workspace"),
                Duration::from_secs(4),
            );
        } else if !folder.is_dir() {
            self.set_error_flash(
                format!("Not a directory: {}", folder.display()),
                Duration::from_secs(5),
            );
        } else {
            self.set_status_flash(
                format!("Folder already in workspace: {}", folder.display()),
                Duration::from_secs(4),
            );
        }
        self.request_redraw();
    }

    fn apply_palette_action(&mut self, action: PaletteAction, prev_mode: PaletteMode) -> bool {
        match action {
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
            PaletteAction::PreviewTheme(preset_id) => {
                let theme = ResolvedTheme::from_preset_id(preset_id);
                self.apply_resolved_theme(theme);
                true
            }
            PaletteAction::CommitTheme(preset_id) => {
                self.theme_preview_backup = None;
                self.config.theme.preset = preset_id.to_string();
                let (theme, _warnings) =
                    ResolvedTheme::from_config_with_warnings(&self.config.theme);
                self.apply_resolved_theme(theme);
                self.persist_config_if_safe();
                if let Some(info) = lumen_core::find_theme_preset(preset_id) {
                    self.set_status_flash(
                        format!("Theme: {}", info.display_name),
                        Duration::from_secs(3),
                    );
                }
                true
            }
            PaletteAction::RevertTheme => {
                if let Some(backup) = self.theme_preview_backup.take() {
                    self.apply_resolved_theme(backup);
                }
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
        }
    }

    fn update_cursor_icon(&mut self) {
        use winit::window::CursorIcon;
        let icon = if self.sidebar_resizing || self.split_dragging {
            CursorIcon::ColResize
        } else if self.editor_scrollbar_drag.is_some() || self.editor_hscrollbar_drag.is_some() {
            CursorIcon::Default
        } else if self.terminal_resizing {
            CursorIcon::RowResize
        } else if let Some((_, axis, _)) = &self.terminal_split_drag {
            match axis {
                TerminalSplitAxis::Right => CursorIcon::ColResize,
                TerminalSplitAxis::Down => CursorIcon::RowResize,
            }
        } else if self.confirm_modal.is_some()
            || self.path_input.is_some()
            || self.palette.is_open()
        {
            CursorIcon::Default
        } else if let Some((x, y)) = self.cursor_pos_px {
            let xf = x as f32;
            let yf = y as f32;
            let metrics = self.current_layout_metrics();
            if metrics.contains_sidebar_resize_handle(xf, yf) {
                CursorIcon::ColResize
            } else if metrics.contains_terminal_resize_handle(xf, yf) {
                CursorIcon::RowResize
            } else {
                let (ws_leaves, ws_dividers) = self.workspace_layout_computed();
                if let Some(div) = ws_dividers.iter().find(|d| {
                    let [dx, dy, dw, dh] = d.hit_rect_px;
                    xf >= dx && xf < dx + dw && yf >= dy && yf < dy + dh
                }) {
                    match div.axis {
                        lumen_core::SplitAxis::Vertical => CursorIcon::ColResize,
                        lumen_core::SplitAxis::Horizontal => CursorIcon::RowResize,
                    }
                } else if self.editor_scrollbar_hover_pane.is_some()
                    || self.editor_hscrollbar_hover_pane.is_some()
                {
                    CursorIcon::Default
                } else if ws_leaves.iter().any(|leaf| {
                    let [lx, ly, lw, lh] = leaf.rect_px;
                    xf >= lx && xf < lx + lw && yf >= ly && yf < ly + lh
                }) {
                    CursorIcon::Text
                } else {
                    CursorIcon::Default
                }
            }
        } else {
            CursorIcon::Default
        };
        if icon != self.last_cursor_icon {
            self.last_cursor_icon = icon;
            if let Some(renderer) = &self.renderer {
                renderer.window().set_cursor(icon);
            }
        }
    }

    fn handle_confirm_modal_key(&mut self, logical_key: &Key) -> bool {
        let Some(modal) = self.confirm_modal.clone() else {
            return false;
        };
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.confirm_modal = None;
                self.request_redraw();
                true
            }
            Key::Character(c) if c.eq_ignore_ascii_case("d") || c.eq_ignore_ascii_case("n") => {
                self.confirm_modal = None;
                match modal.action {
                    PendingConfirmAction::Quit => {
                        self.quit_requested = true;
                    }
                    PendingConfirmAction::CloseTab(_) => {
                        self.close_active_tab();
                    }
                    PendingConfirmAction::SwitchWorkspace(root) => {
                        self.switch_workspace_now(root);
                    }
                }
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Enter) => {
                self.execute_confirm_save(modal.action);
                true
            }
            Key::Character(c) if c.eq_ignore_ascii_case("s") || c.eq_ignore_ascii_case("y") => {
                self.execute_confirm_save(modal.action);
                true
            }
            _ => true,
        }
    }

    fn execute_confirm_save(&mut self, action: PendingConfirmAction) {
        self.confirm_modal = None;
        match action {
            PendingConfirmAction::CloseTab(buf_id) => {
                let has_path = self.buffers.get(buf_id).and_then(Document::path).is_some();
                if !has_path {
                    self.open_save_as_input(buf_id, true, false, None);
                    return;
                }
                self.save_buffer_with_note(buf_id, None);
                if !self.buffers.get(buf_id).is_some_and(Document::is_dirty) {
                    self.close_active_tab();
                }
            }
            PendingConfirmAction::Quit => {
                let dirty_ids = self.dirty_buffer_ids();
                for id in dirty_ids {
                    let has_path = self.buffers.get(id).and_then(Document::path).is_some();
                    if !has_path {
                        self.open_save_as_input(id, false, true, None);
                        return;
                    }
                    self.save_buffer_with_note(id, None);
                    if self.buffers.get(id).is_some_and(Document::is_dirty) {
                        return;
                    }
                }
                self.quit_requested = true;
            }
            PendingConfirmAction::SwitchWorkspace(root) => {
                let dirty_ids = self.dirty_buffer_ids();
                for id in dirty_ids {
                    let has_path = self.buffers.get(id).and_then(Document::path).is_some();
                    if !has_path {
                        self.open_save_as_input(id, false, false, Some(root));
                        return;
                    }
                    self.save_buffer_with_note(id, None);
                    if self.buffers.get(id).is_some_and(Document::is_dirty) {
                        return;
                    }
                }
                self.switch_workspace_now(root);
            }
        }
        self.request_redraw();
    }

    fn handle_path_input_key(&mut self, logical_key: &Key, text: Option<&str>) -> bool {
        if self.path_input.is_none() {
            return false;
        }
        let ctrl = self.modifiers.control_key();
        let alt = self.modifiers.alt_key();
        let cmd = self.modifiers.super_key();
        if ctrl && !alt && !cmd {
            if matches!(logical_key, Key::Character(c) if c.eq_ignore_ascii_case("v")) {
                if let Some(pasted) = self.clipboard_get_text() {
                    let cleaned = pasted.replace(['\r', '\n'], "");
                    if !cleaned.is_empty()
                        && let Some(ref mut input) = self.path_input
                    {
                        input.insert_text(&cleaned);
                        self.request_redraw();
                    }
                }
                return true;
            }
            if matches!(logical_key, Key::Character(c) if c.eq_ignore_ascii_case("u"))
                || matches!(logical_key, Key::Named(NamedKey::Backspace))
            {
                if let Some(ref mut input) = self.path_input {
                    input.clear();
                    self.request_redraw();
                }
                return true;
            }
        }
        let Some(ref mut input) = self.path_input else {
            return false;
        };
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.path_input = None;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Backspace) => {
                input.backspace();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Enter) => {
                let Some(resolved) = input.validate() else {
                    self.request_redraw();
                    return true;
                };
                let mode = input.mode.clone();
                self.path_input = None;
                self.apply_path_input_result(mode, resolved);
                true
            }
            _ => {
                if !self.modifiers.control_key()
                    && !self.modifiers.alt_key()
                    && !self.modifiers.super_key()
                    && let Some(t) = text
                    && !t.is_empty()
                    && !t.chars().any(|ch| ch.is_control())
                {
                    input.insert_text(t);
                    self.request_redraw();
                }
                true
            }
        }
    }

    fn apply_path_input_result(&mut self, mode: PathInputMode, resolved: PathBuf) {
        match mode {
            PathInputMode::SaveAs {
                buffer_id,
                close_after_save,
                quit_after_save,
                switch_workspace_after,
            } => {
                let save_res = match self.buffers.get_mut(buffer_id) {
                    Some(doc) => doc.save_file_as(&resolved),
                    None => return,
                };
                match save_res {
                    Ok(()) => {
                        self.file_tree.refresh();
                        self.workspace_index.rescan();
                        self.refresh_git_branch();
                        self.request_git_head_for_buffer(buffer_id);
                        self.set_status_flash(
                            format!(
                                "Saved as {}",
                                resolved
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("file")
                            ),
                            Duration::from_secs(3),
                        );
                        if close_after_save {
                            self.close_active_tab();
                        } else if quit_after_save {
                            let _ = self.request_quit();
                        } else if let Some(root) = switch_workspace_after {
                            self.request_switch_workspace(root);
                        }
                    }
                    Err(err) => {
                        self.set_error_flash(
                            format!("Save As failed: {err}"),
                            Duration::from_secs(5),
                        );
                    }
                }
            }
            PathInputMode::OpenFolder => {
                self.request_switch_workspace(resolved);
            }
            PathInputMode::AddFolder => {
                self.add_workspace_folder(resolved);
            }
            PathInputMode::NewFolder => match std::fs::create_dir_all(&resolved) {
                Ok(()) => {
                    self.config.ui.sidebar_visible = true;
                    self.apply_config_to_view();
                    self.file_tree.refresh();
                    self.file_tree.reveal_path(&resolved);
                    self.workspace_index.rescan();
                    let name = resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("folder");
                    self.set_status_flash(
                        format!("Created folder '{name}'"),
                        Duration::from_secs(4),
                    );
                }
                Err(err) => {
                    self.set_error_flash(
                        format!("Create folder failed: {err}"),
                        Duration::from_secs(5),
                    );
                }
            },
            PathInputMode::TerminalShell => {
                let shell = resolved.to_string_lossy().trim().to_string();
                if !shell.is_empty() && lumen_term::is_gui_terminal_emulator(&shell) {
                    let name = lumen_term::shell_display_name(&shell);
                    self.set_error_flash(
                        format!(
                            "'{name}' is a GUI terminal emulator, not a CLI shell. Choose a shell such as /bin/bash, /bin/zsh, or /usr/bin/fish."
                        ),
                        Duration::from_secs(6),
                    );
                } else {
                    self.config.terminal.shell = shell.clone();
                    self.global_config.terminal.shell = shell.clone();
                    self.persist_config_if_safe();
                    let msg = if shell.is_empty() {
                        "Terminal shell reset to system default (restart terminal to apply)"
                            .to_string()
                    } else {
                        format!("Terminal shell set to '{shell}' (restart terminal to apply)")
                    };
                    self.set_status_flash(msg, Duration::from_secs(4));
                }
            }
            PathInputMode::SaveProject { workspace_root } => {
                let name = resolved.to_string_lossy().trim().to_string();
                match self.project_store.upsert(&name, &workspace_root) {
                    Ok(idx) => {
                        if let Err(err) = self.project_store.save() {
                            self.set_error_flash(
                                format!("Failed to save projects: {err}"),
                                Duration::from_secs(5),
                            );
                        } else {
                            self.projects_panel.select(idx, self.project_store.len());
                            let vis = self.projects_visible_rows();
                            self.projects_panel
                                .ensure_selected_visible(self.project_store.len(), vis);
                            self.set_status_flash(
                                format!("Saved project '{name}'"),
                                Duration::from_secs(3),
                            );
                        }
                    }
                    Err(err) => {
                        self.set_error_flash(err, Duration::from_secs(4));
                    }
                }
            }
        }
        self.request_redraw();
    }

    fn request_redraw(&self) {
        if let Some(renderer) = &self.renderer {
            renderer.window().request_redraw();
        }
    }

    fn toggle_fullscreen(&mut self) {
        let next = if let Some(renderer) = self.renderer.as_ref() {
            renderer.window().fullscreen().is_none()
        } else {
            !self.window_fullscreen
        };
        self.window_fullscreen = next;
        if let Some(renderer) = self.renderer.as_ref() {
            let target = if next {
                Some(winit::window::Fullscreen::Borderless(None))
            } else {
                None
            };
            renderer.window().set_fullscreen(target);
            renderer.window().request_redraw();
        }
    }

    fn update_window_title(&self) {
        if let Some(renderer) = &self.renderer {
            let doc = self.active_doc();
            let ws_name = self
                .workspace_index
                .root()
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty());
            let is_empty_untitled = doc.path().is_none() && !doc.is_dirty() && doc.len_chars() == 0;
            let dirty_marker = if doc.is_dirty() { " *" } else { "" };
            let title = match (is_empty_untitled, ws_name) {
                (true, Some(ws)) => format!("Lumen — {ws}"),
                (false, Some(ws)) => format!("Lumen — {}{dirty_marker} — {ws}", doc.file_name()),
                _ => format!("Lumen — {}{dirty_marker}", doc.file_name()),
            };
            let mut last = self.last_window_title.borrow_mut();
            if *last != title {
                renderer.window().set_title(&title);
                *last = title;
            }
        }
    }

    fn refresh_git_branch(&mut self) {
        self.git_branch =
            detect_branch_for_doc_or_root(self.active_doc().path(), self.workspace_index.root());
    }

    fn after_tab_changed(&mut self) {
        self.dismiss_lsp_popups();
        if self.search_overlay.is_open() {
            let active_buf = self.active_buffer_id();
            if let Some(doc) = self.buffers.get(active_buf) {
                self.search_overlay.refresh(doc);
            }
        }
        self.refresh_git_branch();
        self.update_window_title();
    }

    fn switch_to_tab(&mut self, index: usize) -> bool {
        let Some(active_pane) = self.active_code_pane() else {
            return false;
        };
        if index == active_pane.active_tab || index >= active_pane.tabs.len() {
            return false;
        }
        self.save_active_pane_view_state();
        let Some(active_pane_mut) = self.active_code_pane_mut() else {
            return false;
        };
        if !active_pane_mut.switch_to(index) {
            return false;
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
        true
    }

    fn format_keybindings_cheatsheet(&self) -> String {
        let mut out = String::new();
        out.push_str("# Lumen Keybindings & Quick Guide\n\n");
        out.push_str(
            "> Generated dynamically from your active keybindings (`keybindings.toml`).\n",
        );
        out.push_str("> Closing this tab will not prompt to save.\n\n");

        out.push_str("## Quick Palette Prefixes (`Ctrl+P`)\n\n");
        out.push_str("- *(no prefix)* — Fuzzy search files in workspace\n");
        out.push_str("- `>` — Command Palette (`Ctrl+Shift+P`)\n");
        out.push_str("- `:` — Go to Line (`42` or `42:8`)\n");
        out.push_str("- `@` — Go to Symbol in File (`Ctrl+Shift+O`)\n\n");

        out.push_str("## Getting Started Tips\n\n");
        out.push_str("- **Drag & drop** files or folders onto the window to open them.\n");
        out.push_str("- **Language Servers (LSP)** start lazily per language (`Ctrl+Shift+L`).\n");
        out.push_str("- **Linux IME tip:** If `Ctrl+Space` is reserved by your desktop, run `LSP: Trigger Completion` from the Command Palette.\n");
        out.push_str("- **Linux WM tip:** If `Alt+Click` drags windows instead of adding cursors, use `Ctrl+Alt+Up` / `Ctrl+Alt+Down`.\n");
        out.push_str("- **Customize shortcuts:** Run `Config: Open keybindings.toml` (auto-reloads on `Ctrl+S`).\n\n");

        out.push_str("## Commands & Active Shortcuts\n\n");
        out.push_str("| Shortcut | Command | ID | Context |\n");
        out.push_str("| --- | --- | --- | --- |\n");

        for entry in lumen_core::builtin_commands() {
            let shortcut = self
                .keymap
                .shortcut_hint_for(entry.id)
                .or_else(|| entry.shortcut_hint.map(str::to_string))
                .unwrap_or_else(|| "—".to_string());
            let context = lumen_core::Keymap::default_context_for(entry.id);
            let ctx_label = match context {
                lumen_core::KeyContext::Global => "global",
                lumen_core::KeyContext::Editor => "editor",
                lumen_core::KeyContext::Sidebar => "sidebar",
                lumen_core::KeyContext::Terminal => "terminal",
                lumen_core::KeyContext::Palette => "palette",
                lumen_core::KeyContext::Search => "search",
            };
            out.push_str(&format!(
                "| `{}` | {} | `{}` | `{}` |\n",
                shortcut,
                entry.label,
                entry.id.as_str(),
                ctx_label
            ));
        }

        if !self.keymap_warnings.is_empty() {
            out.push_str("\n## Keybinding Warnings\n\n");
            for w in &self.keymap_warnings {
                out.push_str(&format!("- {w}\n"));
            }
        }

        out
    }

    fn open_keybindings_cheatsheet(&mut self) {
        if self.active_code_pane_id().is_none() {
            let _ = self.choose_workspace_pane_kind(0);
        }
        let markdown = self.format_keybindings_cheatsheet();
        let doc = Document::from_text_with_language(&markdown, lumen_core::Language::Markdown);
        self.save_active_pane_view_state();
        let replace_empty = self.is_default_empty_untitled_pane();
        let new_id = self.buffers.new_document(doc);
        if let Some(pane) = self.active_code_pane_mut() {
            if replace_empty {
                let old_id = pane.active_buffer_id();
                pane.tabs[0] = new_id;
                pane.active_tab = 0;
                self.buffers.close_buffer(old_id);
            } else {
                pane.open_or_focus_tab(new_id);
            }
        }
        self.focus_target = FocusTarget::Editor;
        self.restore_active_pane_view_state();
        self.after_tab_changed();
        self.set_status_flash("Opened Keybindings Cheatsheet", Duration::from_secs(3));
    }

    fn new_untitled_tab(&mut self) {
        self.save_active_pane_view_state();
        let new_id = self.buffers.new_untitled();
        if let Some(pane) = self.active_code_pane_mut() {
            pane.open_or_focus_tab(new_id);
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn next_tab(&mut self) {
        self.save_active_pane_view_state();
        if let Some(pane) = self.active_code_pane_mut() {
            pane.next_tab();
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn prev_tab(&mut self) {
        self.save_active_pane_view_state();
        if let Some(pane) = self.active_code_pane_mut() {
            pane.prev_tab();
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn close_active_tab(&mut self) {
        let Some(active_pane_id) = self.active_code_pane_id() else {
            return;
        };
        let closed_buffer_id = {
            let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get_mut(&active_pane_id)
            else {
                return;
            };
            let idx = pane.active_tab.min(pane.tabs.len().saturating_sub(1));
            let closed_id = pane.tabs.remove(idx);
            pane.view_states.remove(&closed_id);
            if pane.tabs.is_empty() {
                let new_id = self.buffers.new_untitled();
                pane.tabs.push(new_id);
                pane.active_tab = 0;
            } else {
                pane.active_tab = pane.active_tab.min(pane.tabs.len() - 1);
            }
            closed_id
        };
        if !self.is_buffer_open_anywhere(closed_buffer_id) {
            self.remove_git_diff_state(closed_buffer_id);
            self.on_buffer_closed(closed_buffer_id);
            if let Some(closed_doc) = self.buffers.close_buffer(closed_buffer_id)
                && let Some(closed_path) = closed_doc.path()
            {
                self.lsp_ui.clear_path(closed_path);
                self.lsp_manager.route_did_close(closed_path);
            }
        }
        self.restore_active_pane_view_state();
        self.after_tab_changed();
    }

    fn split_workspace_pane(&mut self, axis: SplitAxis) {
        self.save_active_pane_view_state();
        self.palette.close();
        self.search_overlay.close();
        self.dismiss_lsp_popups();

        let target_id = self.workspace_focused_pane_id;
        let new_id = self.workspace_next_pane_id;
        self.workspace_next_pane_id += 1;

        if !self.workspace_tree.split_leaf(target_id, axis, new_id) {
            let existing =
                std::mem::replace(&mut self.workspace_tree, WorkspaceSplitNode::Leaf(new_id));
            self.workspace_tree = WorkspaceSplitNode::Split {
                axis,
                ratio: lumen_core::DEFAULT_SPLIT_RATIO,
                first: Box::new(existing),
                second: Box::new(WorkspaceSplitNode::Leaf(new_id)),
            };
        }
        self.workspace_panes.insert(
            new_id,
            WorkspacePaneKind::Chooser {
                selected_index: 0,
                hovered_index: None,
            },
        );
        self.workspace_focused_pane_id = new_id;
        self.focus_target = FocusTarget::PaneChooser;
        self.clamp_all_pane_scrolls();
        self.sync_workspace_terminal_pty_sizes();
    }

    fn is_default_empty_untitled_pane(&self) -> bool {
        !self.workspace_is_split()
            && self.active_code_pane().is_some_and(|p| {
                p.tabs.len() == 1
                    && self
                        .buffers
                        .get(p.active_buffer_id())
                        .is_some_and(|d| d.path().is_none() && d.len_chars() == 0)
            })
    }

    fn show_initial_chooser(&mut self) {
        self.workspace_tree = WorkspaceSplitNode::Leaf(1);
        self.workspace_panes.clear();
        self.workspace_panes.insert(
            1,
            WorkspacePaneKind::Chooser {
                selected_index: 0,
                hovered_index: None,
            },
        );
        self.workspace_focused_pane_id = 1;
        self.workspace_next_pane_id = 2;
        self.last_active_code_pane_id = None;
        self.focus_target = FocusTarget::PaneChooser;
    }

    fn choose_workspace_pane_kind(&mut self, choice: usize) -> bool {
        let pane_id = self.workspace_focused_pane_id;
        if !matches!(
            self.workspace_panes.get(&pane_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ) {
            return false;
        }
        match choice {
            0 => {
                // Code: open an empty untitled file until another file is selected.
                let new_buf = self.buffers.new_untitled();
                self.workspace_panes.insert(
                    pane_id,
                    WorkspacePaneKind::Code(PaneState::new(pane_id as usize, new_buf)),
                );
                self.last_active_code_pane_id = Some(pane_id);
                self.focus_target = FocusTarget::Editor;
                self.restore_active_pane_view_state();
                self.after_tab_changed();
                true
            }
            1 => {
                // Terminal: spawn a shell session in this split pane.
                match self.spawn_terminal_session(24, 80) {
                    Ok(session) => {
                        self.workspace_panes.insert(
                            pane_id,
                            WorkspacePaneKind::Terminal(TerminalPaneState::new(pane_id, session)),
                        );
                        self.focus_target = FocusTarget::WorkspaceTerminal;
                        self.sync_workspace_terminal_pty_sizes();
                        self.terminal_wakeup_pending.store(false, Ordering::Release);
                        true
                    }
                    Err(err) => {
                        self.set_error_flash(
                            format!("Terminal failed: {err}"),
                            Duration::from_secs(5),
                        );
                        false
                    }
                }
            }
            _ => false,
        }
    }

    fn workspace_terminal_grid_for_pane(&self, pane_rect_px: [f32; 4]) -> TerminalGridMetrics {
        let scale = self.editor_view.scale_factor_f32();
        let header_h = (lumen_ui::editor_view::TERMINAL_HEADER_HEIGHT_LOGICAL * scale).round();
        let hdr_h = header_h.clamp(0.0, pane_rect_px[3].max(0.0));
        let body_rect_px = [
            pane_rect_px[0],
            pane_rect_px[1] + hdr_h,
            pane_rect_px[2].max(0.0),
            (pane_rect_px[3] - hdr_h).max(0.0),
        ];
        self.terminal_grid_for_body(body_rect_px)
    }

    fn sync_workspace_terminal_pty_sizes(&self) {
        let (leaves, _) = self.workspace_layout_computed();
        for leaf in leaves {
            if let Some(WorkspacePaneKind::Terminal(pane)) = self.workspace_panes.get(&leaf.pane_id)
            {
                let grid = self.workspace_terminal_grid_for_pane(leaf.rect_px);
                if grid.body_rect_px[2] > 0.0 && grid.body_rect_px[3] > 0.0 {
                    let _ = pane.session.resize(grid.rows, grid.cols);
                }
            }
        }
    }

    fn split_pane(&mut self, axis: SplitAxis) {
        self.split_workspace_pane(axis);
    }

    fn focus_workspace_pane_id(&mut self, pane_id: u64) -> bool {
        if !self.workspace_panes.contains_key(&pane_id) {
            return false;
        }
        if pane_id == self.workspace_focused_pane_id {
            match self.workspace_panes.get(&pane_id) {
                Some(WorkspacePaneKind::Code(_)) => self.focus_target = FocusTarget::Editor,
                Some(WorkspacePaneKind::Terminal(_)) => {
                    self.focus_target = FocusTarget::WorkspaceTerminal
                }
                Some(WorkspacePaneKind::Chooser { .. }) => {
                    self.focus_target = FocusTarget::PaneChooser
                }
                None => {}
            }
            return false;
        }
        self.save_active_pane_view_state();
        self.workspace_focused_pane_id = pane_id;
        match self.workspace_panes.get(&pane_id) {
            Some(WorkspacePaneKind::Code(_)) => {
                self.last_active_code_pane_id = Some(pane_id);
                self.focus_target = FocusTarget::Editor;
                self.restore_active_pane_view_state();
                self.after_tab_changed();
            }
            Some(WorkspacePaneKind::Terminal(_)) => {
                self.focus_target = FocusTarget::WorkspaceTerminal;
            }
            Some(WorkspacePaneKind::Chooser { .. }) => {
                self.focus_target = FocusTarget::PaneChooser;
            }
            None => {}
        }
        true
    }

    fn focus_workspace_pane_offset(&mut self, delta: isize) -> bool {
        let order = self.workspace_leaf_ids();
        if order.len() <= 1 {
            return false;
        }
        let cur = order
            .iter()
            .position(|&id| id == self.workspace_focused_pane_id)
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(order.len() as isize) as usize;
        self.focus_workspace_pane_id(order[next])
    }

    fn focus_workspace_pane_number(&mut self, one_based: usize) -> bool {
        let order = self.workspace_leaf_ids();
        if let Some(&id) = order.get(one_based.saturating_sub(1)) {
            self.focus_workspace_pane_id(id);
            return true;
        }
        false
    }

    fn focus_other_pane(&mut self) -> bool {
        self.focus_workspace_pane_offset(1)
    }

    fn close_active_pane_or_quit(&mut self) -> bool {
        if self.workspace_is_split() {
            self.close_active_pane()
        } else {
            let _ = self.request_quit();
            true
        }
    }

    fn close_active_pane(&mut self) -> bool {
        if !self.workspace_is_split() {
            return false;
        }
        self.save_active_pane_view_state();
        let target_id = self.workspace_focused_pane_id;
        // UX-014: Prevent closing the last remaining Code pane if it holds dirty buffers
        // that would become orphaned with no visible tab or pane.
        let has_other_code_pane = self
            .workspace_panes
            .iter()
            .any(|(&id, kind)| id != target_id && matches!(kind, WorkspacePaneKind::Code(_)));
        if !has_other_code_pane
            && let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get(&target_id)
        {
            let dirty_names: Vec<String> = pane
                .tabs
                .iter()
                .filter_map(|&buf_id| {
                    let doc = self.buffers.get(buf_id)?;
                    if doc.is_dirty() {
                        Some(doc.file_name().to_string())
                    } else {
                        None
                    }
                })
                .collect();
            if !dirty_names.is_empty() {
                self.set_error_flash(
                    format!(
                        "Save or discard {} unsaved file(s) before closing the last editor pane",
                        dirty_names.len()
                    ),
                    Duration::from_secs(4),
                );
                return false;
            }
        }
        let order = self.workspace_leaf_ids();
        let pos = order.iter().position(|&id| id == target_id).unwrap_or(0);

        if !self.workspace_tree.remove_leaf(target_id) {
            return false;
        }
        if let Some(removed) = self.workspace_panes.remove(&target_id) {
            match removed {
                WorkspacePaneKind::Code(pane) => {
                    for buf_id in pane.tabs {
                        if self.is_buffer_open_anywhere(buf_id) {
                            continue;
                        }
                        if self.buffers.get(buf_id).is_some_and(Document::is_dirty) {
                            if let Some(surviving_code) = self.active_code_pane_mut() {
                                surviving_code.tabs.push(buf_id);
                                if let Some(view) = pane.view_states.get(&buf_id).cloned() {
                                    surviving_code.view_states.insert(buf_id, view);
                                }
                            }
                        } else if self.buffers.buffer_ids().len() > 1 {
                            self.remove_git_diff_state(buf_id);
                            self.on_buffer_closed(buf_id);
                            if let Some(doc) = self.buffers.close_buffer(buf_id)
                                && let Some(closed_path) = doc.path()
                            {
                                self.lsp_ui.clear_path(closed_path);
                                self.lsp_manager.route_did_close(closed_path);
                            }
                        }
                    }
                }
                WorkspacePaneKind::Terminal(mut term) => {
                    term.session.kill();
                }
                WorkspacePaneKind::Chooser { .. } => {}
            }
        }
        let remaining = self.workspace_leaf_ids();
        if let Some(&next_id) = remaining
            .get(pos.min(remaining.len().saturating_sub(1)))
            .or_else(|| remaining.first())
        {
            self.workspace_focused_pane_id = next_id;
            match self.workspace_panes.get(&next_id) {
                Some(WorkspacePaneKind::Code(_)) => {
                    self.last_active_code_pane_id = Some(next_id);
                    self.focus_target = FocusTarget::Editor;
                    self.restore_active_pane_view_state();
                    self.after_tab_changed();
                }
                Some(WorkspacePaneKind::Terminal(_)) => {
                    self.focus_target = FocusTarget::WorkspaceTerminal;
                }
                Some(WorkspacePaneKind::Chooser { .. }) => {
                    self.focus_target = FocusTarget::PaneChooser;
                }
                None => {}
            }
        }
        self.clamp_all_pane_scrolls();
        self.sync_workspace_terminal_pty_sizes();
        true
    }

    fn switch_split_orientation(&mut self) -> bool {
        if !self
            .workspace_tree
            .switch_orientation_near(self.workspace_focused_pane_id)
        {
            return false;
        }
        self.clamp_all_pane_scrolls();
        self.sync_workspace_terminal_pty_sizes();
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
        let (leaves, _) = self.workspace_layout_computed();
        let scale = self.editor_view.scale_factor_f32();
        let tab_bar_override = if !self.workspace_is_split() {
            let base = self.editor_view.metrics(1);
            Some([0.0, 0.0, base.screen_w_px, base.tab_bar_h_px])
        } else {
            None
        };
        let show_split_number = leaves.len() > 1;
        for (leaf_idx, leaf) in leaves.into_iter().enumerate() {
            let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get(&leaf.pane_id)
            else {
                continue;
            };
            let lines = self
                .buffers
                .get(pane.active_buffer_id())
                .map_or(1, Document::len_lines);
            let pane_rect = self
                .editor_view
                .build_pane_rect(leaf.rect_px, lines, tab_bar_override);
            let (badge, tabs_rect) = split_badge_partition(
                pane_rect.tab_bar,
                show_split_number.then_some(leaf_idx + 1),
                scale,
            );
            if let Some(badge) = badge {
                let [bx, by, bw, bh] = badge.rect_px;
                if (x_px as f32) >= bx
                    && (x_px as f32) < bx + bw
                    && (y_px as f32) >= by
                    && (y_px as f32) < by + bh
                {
                    let prev_focus = self.focus_target;
                    let prev_pane = self.workspace_focused_pane_id;
                    if leaf.pane_id != self.workspace_focused_pane_id {
                        self.focus_workspace_pane_id(leaf.pane_id);
                    }
                    self.focus_target = FocusTarget::Editor;
                    return prev_focus != self.focus_target || prev_pane != leaf.pane_id;
                }
            }
            let tabs = self.buffers.tab_infos_for(&pane.tabs, pane.active_tab);
            let layout = TabBarLayout::compute_in_rect(&tabs, tabs_rect, scale);
            if let Some(tab_idx) = layout.hit_test(x_px as f32, y_px as f32) {
                let prev_focus = self.focus_target;
                if leaf.pane_id != self.workspace_focused_pane_id {
                    self.focus_workspace_pane_id(leaf.pane_id);
                }
                self.focus_target = FocusTarget::Editor;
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
            if server_kind_for_language(doc.language()).or_else(|| server_kind_for_path(path))
                != Some(kind)
            {
                continue;
            }
            if !seen.insert(normalize_path(path)) {
                continue;
            }
            let lang_id = if doc.language() != lumen_core::Language::PlainText {
                language_id_for_language(doc.language())
            } else {
                language_id_for_path(path)
            };
            docs.push(OpenDocument::new(path.to_path_buf(), lang_id, doc.text()));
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
                    self.set_status_flash(format!("LSP failed: {err}"), Duration::from_secs(5));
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
        self.last_hover_target = None;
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
            self.code_action_resolve_generation
                .fetch_add(1, Ordering::AcqRel);
        }
        if self.rename_popup.is_visible()
            || self.pending_prepare_rename.is_some()
            || self.pending_rename.is_some()
        {
            self.cancel_pending_rename_requests();
            self.rename_generation.fetch_add(1, Ordering::AcqRel);
            self.rename_popup.close();
        }
        if self.pending_symbols.is_some() {
            self.cancel_pending_symbols();
            self.symbols_generation.fetch_add(1, Ordering::AcqRel);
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

    fn active_buffer_lsp_context(&self) -> Option<(BufferId, usize, LspServerKind, PathBuf)> {
        let buf_id = self.active_buffer_id();
        let doc = self.buffers.get(buf_id)?;
        let path = doc.path()?.to_path_buf();
        let kind =
            server_kind_for_language(doc.language()).or_else(|| server_kind_for_path(&path))?;
        Some((
            buf_id,
            self.active_code_pane_id().unwrap_or(1) as usize,
            kind,
            path,
        ))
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
            .any(|t| t.chars().count() == 1 && t.starts_with(c))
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
            generation, kind, path, buffer_id, pane_id, line, col_chars, origin,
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
        if !self.buffers.contains(buffer_id) || self.active_buffer_id() != buffer_id {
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
        if buf_id != self.active_buffer_id() {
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
        let Some(active_id) = self.active_code_pane_id() else {
            return 0.0;
        };
        let order = self.workspace_leaf_ids();
        let Some(&pane_id) = order.get(pane_idx) else {
            return 0.0;
        };
        if pane_id == active_id {
            return self.get_active_scroll_y();
        }
        let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get(&pane_id) else {
            return 0.0;
        };
        let Some(pane_rect) = self.code_pane_rect_for_id(pane_id) else {
            return 0.0;
        };
        let buf_id = pane.active_buffer_id();
        let total_lines = self.buffers.get(buf_id).map_or(1, Document::len_lines);
        let vs = pane.view_states.get(&buf_id).cloned().unwrap_or_default();
        self.editor_view
            .clamp_scroll_for_pane(vs.scroll_y, &pane_rect, total_lines)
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
        let anchor = self.caret_rect_px_for_pane(pane_idx, line, col).unwrap_or([
            pane.editor[0] + 8.0,
            pane.editor[1] + 8.0,
            2.0,
            18.0,
        ]);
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
        let anchor = self.caret_rect_px_for_pane(pane_idx, line, col).unwrap_or([
            pane.editor[0] + 8.0,
            pane.editor[1] + 8.0,
            32.0,
            18.0,
        ]);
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
            self.request_hover_now(generation, kind, path, buffer_id, pane_idx, line, col);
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
            if covers && best.is_none_or(|b| item.severity < b.severity) {
                best = Some(item);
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
        let pane_id = self.workspace_leaf_ids().get(pane_idx).copied()?;
        let WorkspacePaneKind::Code(pane) = self.workspace_panes.get(&pane_id)? else {
            return None;
        };
        let buf_id = pane.active_buffer_id();
        let doc = self.buffers.get(buf_id)?;
        let path = doc.path()?;
        let kind = server_kind_for_path(path)?;
        let pane_rect = metrics.panes[pane_idx];
        let scroll = self.pane_scroll_y_for(pane_idx);
        let (line, col) = self
            .editor_view
            .pixel_to_line_col_in_pane(&pane_rect, scroll, doc, x, y);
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

    fn cancel_hover_pending(&mut self) {
        self.hover_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(old) = self.active_hover_request.take() {
            self.lsp_manager.cancel_request(old.kind, old.request_id);
        }
        if let Some(tx) = &self.ui_debounce_tx {
            let _ = tx.send(UiDebounceMsg::CancelHover);
        }
    }

    fn update_hover_target_for_cursor(&mut self, x: f64, y: f64) -> bool {
        let mut changed = false;
        if self.completion_popup.is_visible() {
            if self.last_hover_target.take().is_some()
                && let Some(tx) = &self.ui_debounce_tx
            {
                let _ = tx.send(UiDebounceMsg::CancelHover);
            }
            if self.hover_tooltip.visible {
                self.dismiss_hover_tooltip();
                changed = true;
            }
            return changed;
        }
        let target = if self.config.lsp.hover_on_mouse {
            self.hover_target_at_cursor(x, y)
        } else {
            None
        };
        if self.hover_tooltip.visible {
            if let Some(layout) = self.hover_tooltip_layout_for()
                && self.hover_tooltip.contains_px(&layout, x as f32, y as f32)
            {
                // Pointer is over the tooltip itself: keep it, drop pending work.
                if self.last_hover_target.take().is_some()
                    && let Some(tx) = &self.ui_debounce_tx
                {
                    let _ = tx.send(UiDebounceMsg::CancelHover);
                }
                return false;
            }
            if let Some((b, p, _, _, l, c)) = &target
                && hover_key_unchanged(self.last_hover_target, (*b, *p, *l, *c))
            {
                // Pointer still on the tooltip's anchor token.
                return false;
            }
            self.dismiss_hover_tooltip();
            changed = true;
        }
        if !self.config.lsp.hover_on_mouse {
            if self.last_hover_target.take().is_some()
                && let Some(tx) = &self.ui_debounce_tx
            {
                let _ = tx.send(UiDebounceMsg::CancelHover);
            }
            return changed;
        }
        match target {
            Some((buffer_id, pane_id, kind, path, line, col)) => {
                let key = (buffer_id, pane_id, line, col);
                if !self.lsp_ready_for_kind(kind) {
                    if self.last_hover_target.take().is_some() {
                        self.cancel_hover_pending();
                    }
                    return changed;
                }
                if hover_key_unchanged(self.last_hover_target, key) {
                    return changed;
                }
                self.last_hover_target = Some(key);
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
                if self.last_hover_target.take().is_some() || self.active_hover_request.is_some() {
                    self.cancel_hover_pending();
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
        let active_buf = self.active_buffer_id();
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
        let active_buf = self.active_buffer_id();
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
            pane_id: self.active_code_pane_id().map(|id| id as usize),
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
                buffers.find_by_path(&loc.path).is_some() || std::fs::File::open(&loc.path).is_ok()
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
            && self.workspace_is_split()
            && self.active_code_pane_id() != Some(pane_id as u64)
            && matches!(
                self.workspace_panes.get(&(pane_id as u64)),
                Some(WorkspacePaneKind::Code(_))
            )
        {
            self.focus_workspace_pane_id(pane_id as u64);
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
            let active_buf = self.active_buffer_id();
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
            self.palette_symbols_buffer = Some(self.active_buffer_id());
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
            self.palette
                .set_symbols_hint(Some("Document symbols not supported by server".to_string()));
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
            self.set_error_flash(
                "Rename not supported by language server",
                Duration::from_secs(4),
            );
            return;
        }
        let (line, col_chars) = {
            let doc = self.active_doc();
            doc.line_col()
        };
        self.cancel_pending_rename_requests();
        let generation = self.rename_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if self.lsp_manager.supports_prepare_rename(kind) {
            if let Some(request_id) = self
                .lsp_manager
                .route_prepare_rename(&path, line, col_chars)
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

    #[allow(clippy::too_many_arguments)]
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
            self.rename_popup
                .set_error("Cannot rename in an untitled buffer");
            self.request_redraw();
            return;
        };
        let Some(kind) = server_kind_for_path(&path) else {
            self.rename_popup
                .set_error("No language server for this file");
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
            if self.buffers.contains(buf_id) {
                self.clamp_all_code_pane_views(buf_id);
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
        let (total_edits, total_files, open_mutated) =
            match self.apply_workspace_edit_pipeline(&edits_by_path, &unsupported_ops) {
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
                self.set_error_flash(
                    "Formatting unavailable for this server",
                    Duration::from_secs(4),
                );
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
                    let norm = normalize_path(p);
                    self.effective_config_path()
                        .is_some_and(|cp| norm == normalize_path(&cp))
                        || norm == normalize_path(&self.effective_workspace_config_path())
                });
                let is_keybindings_file = saved_path.as_deref().is_some_and(|p| {
                    self.effective_keybindings_path()
                        .is_some_and(|kp| normalize_path(p) == normalize_path(&kp))
                });
                if is_config_file {
                    self.reload_and_apply_config();
                } else if is_keybindings_file {
                    self.reload_and_apply_keybindings();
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

    #[allow(clippy::too_many_arguments)]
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
        let Some((current_revision, path)) = self.buffers.get(buffer_id).map(|doc| {
            (
                doc.undo_history().revision(),
                doc.path().map(Path::to_path_buf),
            )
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
        let saved_scroll = if buffer_id == self.active_buffer_id() {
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
            self.set_error_flash(
                format!("Format apply failed: {err}"),
                Duration::from_secs(5),
            );
            if save_after {
                self.save_buffer_with_note(buffer_id, Some("Saved (format failed)".to_string()));
            }
            self.request_redraw();
            return;
        }
        if self.buffers.contains(buffer_id) {
            self.clamp_all_code_pane_views(buffer_id);
        }
        if buffer_id == self.active_buffer_id() {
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
        let anchor = self.caret_rect_px_for_pane(pane_idx, line, col).unwrap_or([
            pane.editor[0] + 8.0,
            pane.editor[1] + 8.0,
            2.0,
            18.0,
        ]);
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
            self.set_error_flash(
                "Code actions unavailable for this server",
                Duration::from_secs(4),
            );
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
                        && (item.line > start_line
                            || item.col_end == usize::MAX
                            || item.col_end >= start_col)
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
                            lumen_core::DiagnosticSeverity::Error => {
                                lsp_types::DiagnosticSeverity::ERROR
                            }
                            lumen_core::DiagnosticSeverity::Warning => {
                                lsp_types::DiagnosticSeverity::WARNING
                            }
                            lumen_core::DiagnosticSeverity::Info => {
                                lsp_types::DiagnosticSeverity::INFORMATION
                            }
                            lumen_core::DiagnosticSeverity::Hint => {
                                lsp_types::DiagnosticSeverity::HINT
                            }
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
            self.set_error_flash(
                format!("Code actions failed: {err}"),
                Duration::from_secs(5),
            );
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
            self.set_error_flash(
                format!("Code action disabled: {reason}"),
                Duration::from_secs(4),
            );
            return;
        }
        let Some(buffer_id) = self
            .buffers
            .contains(self.active_buffer_id())
            .then(|| self.active_buffer_id())
            .or_else(|| {
                self.buffers.buffer_ids().iter().copied().find(|id| {
                    self.buffers
                        .get(*id)
                        .and_then(|d| d.path())
                        .and_then(server_kind_for_path)
                        .is_some()
                })
            })
        else {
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
            if let Some(request_id) = self.lsp_manager.route_resolve_code_action(kind, raw_json) {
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
            if let Err(err) =
                self.apply_workspace_edit_pipeline(&edit.edits_by_path, &edit.unsupported_ops)
            {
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
            self.set_error_flash(
                "Code action requires resolve support",
                Duration::from_secs(4),
            );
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
            self.set_error_flash(
                "Language server cannot execute command",
                Duration::from_secs(4),
            );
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
                self.set_error_flash(
                    format!("Code action disabled: {reason}"),
                    Duration::from_secs(4),
                );
                return;
            }
            self.code_action_popup.close();
            return;
        };
        if let Some(reason) = &item.disabled_reason {
            self.set_error_flash(
                format!("Code action disabled: {reason}"),
                Duration::from_secs(4),
            );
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
        Some(
            self.rename_popup
                .layout(anchor, pane.editor, metrics.scale_factor),
        )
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
            extra_roots,
            layout: saved_layout,
            sidebar_visible,
            sidebar_width,
            terminal: saved_terminal,
            workspace_tree: saved_workspace_tree,
            focused_pane_id: saved_focused_pane_id,
            ..
        } = state;
        for extra in extra_roots {
            self.file_tree.add_root(extra);
        }
        let mut skipped = 0usize;
        let mut restored_any = false;
        let mut restored_terminal_pane = false;
        if let Some(saved_tree) = saved_workspace_tree {
            let mut next_id = 1u64;
            let mut new_panes = HashMap::new();
            let mut focused_id = None;
            let mut first_code_id = None;
            let tree = self.restore_workspace_node(
                saved_tree,
                saved_focused_pane_id,
                &mut next_id,
                &mut new_panes,
                &mut focused_id,
                &mut first_code_id,
                &mut skipped,
                &mut restored_any,
                &mut restored_terminal_pane,
            );
            let mut leaf_ids = Vec::new();
            tree.leaf_ids(&mut leaf_ids);
            let active_id = focused_id
                .or_else(|| leaf_ids.first().copied())
                .unwrap_or(1);
            self.workspace_tree = tree;
            self.workspace_panes = new_panes;
            self.workspace_focused_pane_id = active_id;
            self.workspace_next_pane_id = next_id.max(2);
            self.last_active_code_pane_id = if matches!(
                self.workspace_panes.get(&active_id),
                Some(WorkspacePaneKind::Code(_))
            ) {
                Some(active_id)
            } else {
                first_code_id
            };
            let is_single_empty_code = !self.workspace_tree.is_split()
                && !restored_any
                && matches!(
                    self.workspace_panes.get(&active_id),
                    Some(WorkspacePaneKind::Code(_))
                );
            if is_single_empty_code {
                self.show_initial_chooser();
            } else {
                self.focus_target = match self.workspace_panes.get(&active_id) {
                    Some(WorkspacePaneKind::Chooser { .. }) => FocusTarget::PaneChooser,
                    Some(WorkspacePaneKind::Terminal(_)) => FocusTarget::WorkspaceTerminal,
                    _ => FocusTarget::Editor,
                };
                if let Some(fallback_id) = initial_id
                    && !self.is_buffer_open_anywhere(fallback_id)
                    && self.buffers.buffer_ids().len() > 1
                {
                    self.remove_git_diff_state(fallback_id);
                    self.on_buffer_closed(fallback_id);
                    self.buffers.close_buffer(fallback_id);
                }
            }
        } else {
            match saved_layout {
                SavedLayout::Single(pane) => {
                    let restored =
                        self.restore_saved_pane(pane, 1, &mut skipped, &mut restored_any);
                    self.workspace_tree = WorkspaceSplitNode::Leaf(1);
                    self.workspace_panes.clear();
                    self.workspace_panes
                        .insert(1, WorkspacePaneKind::Code(restored));
                    self.workspace_focused_pane_id = 1;
                    self.workspace_next_pane_id = 2;
                    self.last_active_code_pane_id = Some(1);
                }
                SavedLayout::Split {
                    axis,
                    ratio,
                    panes,
                    active_pane,
                } => {
                    let p0 = self.restore_saved_pane(
                        panes[0].clone(),
                        1,
                        &mut skipped,
                        &mut restored_any,
                    );
                    let p1 = self.restore_saved_pane(
                        panes[1].clone(),
                        2,
                        &mut skipped,
                        &mut restored_any,
                    );
                    let clamped_ratio = if ratio.is_finite() {
                        ratio.clamp(lumen_core::MIN_SPLIT_RATIO, lumen_core::MAX_SPLIT_RATIO)
                    } else {
                        lumen_core::DEFAULT_SPLIT_RATIO
                    };
                    self.workspace_tree = WorkspaceSplitNode::Split {
                        axis,
                        ratio: clamped_ratio,
                        first: Box::new(WorkspaceSplitNode::Leaf(1)),
                        second: Box::new(WorkspaceSplitNode::Leaf(2)),
                    };
                    self.workspace_panes.clear();
                    self.workspace_panes.insert(1, WorkspacePaneKind::Code(p0));
                    self.workspace_panes.insert(2, WorkspacePaneKind::Code(p1));
                    let active_id = if active_pane.min(1) == 1 { 2 } else { 1 };
                    self.workspace_focused_pane_id = active_id;
                    self.workspace_next_pane_id = 3;
                    self.last_active_code_pane_id = Some(active_id);
                }
            }
            if !restored_any {
                self.show_initial_chooser();
            } else if let Some(fallback_id) = initial_id
                && !self.is_buffer_open_anywhere(fallback_id)
                && self.buffers.buffer_ids().len() > 1
            {
                self.remove_git_diff_state(fallback_id);
                self.on_buffer_closed(fallback_id);
                self.buffers.close_buffer(fallback_id);
            }
        }
        self.config.ui.sidebar_visible = sidebar_visible;
        if let Some(width) = sidebar_width
            && width.is_finite()
        {
            self.config.ui.sidebar_width = width;
        }
        self.apply_config_to_view();
        if restored_terminal_pane {
            self.sync_workspace_terminal_pty_sizes();
            self.terminal_wakeup_pending.store(false, Ordering::Release);
        }
        if let Some(term_state) = saved_terminal {
            self.restore_terminal_session_state(term_state);
        }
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

    fn saved_pane_for(&self, is_active: bool, pane: &PaneState) -> SavedPane {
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

    #[allow(clippy::too_many_arguments)]
    fn restore_workspace_node(
        &mut self,
        node: SavedWorkspaceNode,
        saved_focused: Option<usize>,
        next_id: &mut u64,
        panes: &mut HashMap<u64, WorkspacePaneKind>,
        focused_id: &mut Option<u64>,
        first_code_id: &mut Option<u64>,
        skipped: &mut usize,
        restored_any: &mut bool,
        restored_terminal_pane: &mut bool,
    ) -> WorkspaceSplitNode {
        match node {
            SavedWorkspaceNode::Leaf { id, pane } => {
                let assigned_id = *next_id;
                *next_id += 1;
                if saved_focused == Some(id) && focused_id.is_none() {
                    *focused_id = Some(assigned_id);
                }
                let kind = match pane {
                    SavedWorkspacePane::Code(saved_pane) => {
                        let restored = self.restore_saved_pane(
                            saved_pane,
                            assigned_id as usize,
                            skipped,
                            restored_any,
                        );
                        if first_code_id.is_none() {
                            *first_code_id = Some(assigned_id);
                        }
                        WorkspacePaneKind::Code(restored)
                    }
                    SavedWorkspacePane::Terminal => match self.spawn_terminal_session(24, 80) {
                        Ok(session) => {
                            *restored_terminal_pane = true;
                            WorkspacePaneKind::Terminal(TerminalPaneState::new(
                                assigned_id,
                                session,
                            ))
                        }
                        Err(_) => WorkspacePaneKind::Chooser {
                            selected_index: 1,
                            hovered_index: None,
                        },
                    },
                    SavedWorkspacePane::Chooser { selected } => WorkspacePaneKind::Chooser {
                        selected_index: selected.min(1),
                        hovered_index: None,
                    },
                };
                panes.insert(assigned_id, kind);
                WorkspaceSplitNode::Leaf(assigned_id)
            }
            SavedWorkspaceNode::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let clamped_ratio = if ratio.is_finite() {
                    ratio.clamp(lumen_core::MIN_SPLIT_RATIO, lumen_core::MAX_SPLIT_RATIO)
                } else {
                    lumen_core::DEFAULT_SPLIT_RATIO
                };
                let first_node = self.restore_workspace_node(
                    *first,
                    saved_focused,
                    next_id,
                    panes,
                    focused_id,
                    first_code_id,
                    skipped,
                    restored_any,
                    restored_terminal_pane,
                );
                let second_node = self.restore_workspace_node(
                    *second,
                    saved_focused,
                    next_id,
                    panes,
                    focused_id,
                    first_code_id,
                    skipped,
                    restored_any,
                    restored_terminal_pane,
                );
                WorkspaceSplitNode::Split {
                    axis,
                    ratio: clamped_ratio,
                    first: Box::new(first_node),
                    second: Box::new(second_node),
                }
            }
        }
    }

    fn build_saved_workspace_node(
        &self,
        node: &WorkspaceSplitNode,
        active_code_id: Option<u64>,
    ) -> SavedWorkspaceNode {
        match node {
            WorkspaceSplitNode::Leaf(id) => {
                let pane = match self.workspace_panes.get(id) {
                    Some(WorkspacePaneKind::Code(p)) => SavedWorkspacePane::Code(
                        self.saved_pane_for(active_code_id == Some(*id), p),
                    ),
                    Some(WorkspacePaneKind::Terminal(_)) => SavedWorkspacePane::Terminal,
                    Some(WorkspacePaneKind::Chooser { selected_index, .. }) => {
                        SavedWorkspacePane::Chooser {
                            selected: (*selected_index).min(1),
                        }
                    }
                    None => SavedWorkspacePane::Chooser { selected: 0 },
                };
                SavedWorkspaceNode::Leaf {
                    id: *id as usize,
                    pane,
                }
            }
            WorkspaceSplitNode::Split {
                axis,
                ratio,
                first,
                second,
            } => SavedWorkspaceNode::Split {
                axis: *axis,
                ratio: *ratio,
                first: Box::new(self.build_saved_workspace_node(first, active_code_id)),
                second: Box::new(self.build_saved_workspace_node(second, active_code_id)),
            },
        }
    }

    fn build_session_state(&self, workspace_root: &Path) -> SessionState {
        let active_code_id = self.active_code_pane_id();
        let saved_workspace_tree =
            self.build_saved_workspace_node(&self.workspace_tree, active_code_id);
        let layout = match &self.workspace_tree {
            WorkspaceSplitNode::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                if let (WorkspaceSplitNode::Leaf(id0), WorkspaceSplitNode::Leaf(id1)) =
                    (first.as_ref(), second.as_ref())
                    && let (Some(WorkspacePaneKind::Code(p0)), Some(WorkspacePaneKind::Code(p1))) =
                        (self.workspace_panes.get(id0), self.workspace_panes.get(id1))
                {
                    let active_pane = if active_code_id == Some(*id1) { 1 } else { 0 };
                    SavedLayout::Split {
                        axis: *axis,
                        ratio: *ratio,
                        panes: [
                            self.saved_pane_for(active_pane == 0, p0),
                            self.saved_pane_for(active_pane == 1, p1),
                        ],
                        active_pane,
                    }
                } else if let Some(pane) = self.active_code_pane() {
                    SavedLayout::Single(self.saved_pane_for(true, pane))
                } else {
                    SavedLayout::Single(SavedPane {
                        tabs: Vec::new(),
                        active_tab: 0,
                        views: Vec::new(),
                    })
                }
            }
            WorkspaceSplitNode::Leaf(id) => {
                if let Some(WorkspacePaneKind::Code(pane)) = self.workspace_panes.get(id) {
                    SavedLayout::Single(self.saved_pane_for(true, pane))
                } else {
                    SavedLayout::Single(SavedPane {
                        tabs: Vec::new(),
                        active_tab: 0,
                        views: Vec::new(),
                    })
                }
            }
        };
        let terminal = self.build_saved_terminal_session();
        SessionState::new(
            workspace_root.to_path_buf(),
            layout,
            self.editor_view.sidebar_visible(),
            Some(self.editor_view.sidebar_width_logical()),
        )
        .with_extra_roots(self.file_tree.extra_roots().to_vec())
        .with_terminal(terminal)
        .with_workspace_tree(
            Some(saved_workspace_tree),
            Some(self.workspace_focused_pane_id as usize),
        )
    }

    fn build_saved_terminal_session(&self) -> Option<SavedTerminalSession> {
        let tree = self.terminal_split_tree.as_ref()?;
        let mut order = Vec::new();
        tree.leaf_ids(&mut order);
        if order.is_empty() {
            return None;
        }
        fn convert_node(node: &TerminalSplitNode, order: &[u64]) -> SavedTerminalNode {
            match node {
                TerminalSplitNode::Leaf(id) => {
                    let idx = order.iter().position(|x| x == id).unwrap_or(0);
                    SavedTerminalNode::Leaf(idx)
                }
                TerminalSplitNode::Split {
                    axis,
                    ratio,
                    first,
                    second,
                } => SavedTerminalNode::Split {
                    axis: match axis {
                        TerminalSplitAxis::Right => SavedTerminalSplitAxis::Right,
                        TerminalSplitAxis::Down => SavedTerminalSplitAxis::Down,
                    },
                    ratio: *ratio,
                    first: Box::new(convert_node(first, order)),
                    second: Box::new(convert_node(second, order)),
                },
            }
        }
        let focused_pane = self
            .terminal_focused_pane_id
            .and_then(|id| order.iter().position(|x| *x == id))
            .unwrap_or(0);
        Some(SavedTerminalSession {
            visible: self.terminal_visible,
            focused: self.focus_target == FocusTarget::Terminal,
            height: self.config.terminal.height,
            fullscreen: self.terminal_pane_fullscreen,
            split_tree: Some(convert_node(tree, &order)),
            focused_pane,
        })
    }

    fn restore_terminal_session_state(&mut self, saved: SavedTerminalSession) {
        self.shutdown_terminal();
        if saved.height.is_finite() && saved.height > 0.0 {
            self.config.terminal.height = saved.height.clamp(100.0, 800.0);
        }
        let Some(saved_tree) = saved.split_tree else {
            return;
        };

        fn count_leaves(node: &SavedTerminalNode) -> usize {
            match node {
                SavedTerminalNode::Leaf(_) => 1,
                SavedTerminalNode::Split { first, second, .. } => {
                    count_leaves(first) + count_leaves(second)
                }
            }
        }
        let leaf_count = count_leaves(&saved_tree).max(1);
        let mut spawned_ids = Vec::with_capacity(leaf_count);
        for _ in 0..leaf_count {
            match self.spawn_terminal_session(24, 80) {
                Ok(session) => {
                    let id = self.terminal_next_pane_id;
                    self.terminal_next_pane_id += 1;
                    self.terminal_panes
                        .push(TerminalPaneState::new(id, session));
                    spawned_ids.push(id);
                }
                Err(_) => break,
            }
        }
        if spawned_ids.is_empty() {
            return;
        }

        fn rebuild_node(
            node: &SavedTerminalNode,
            spawned_ids: &[u64],
            next_leaf: &mut usize,
        ) -> Option<TerminalSplitNode> {
            match node {
                SavedTerminalNode::Leaf(_) => {
                    let idx = *next_leaf;
                    *next_leaf += 1;
                    spawned_ids.get(idx).copied().map(TerminalSplitNode::Leaf)
                }
                SavedTerminalNode::Split {
                    axis,
                    ratio,
                    first,
                    second,
                } => {
                    let f = rebuild_node(first, spawned_ids, next_leaf);
                    let s = rebuild_node(second, spawned_ids, next_leaf);
                    match (f, s) {
                        (Some(f), Some(s)) => Some(TerminalSplitNode::Split {
                            axis: match axis {
                                SavedTerminalSplitAxis::Right => TerminalSplitAxis::Right,
                                SavedTerminalSplitAxis::Down => TerminalSplitAxis::Down,
                            },
                            ratio: if ratio.is_finite() {
                                ratio.clamp(0.15, 0.85)
                            } else {
                                0.5
                            },
                            first: Box::new(f),
                            second: Box::new(s),
                        }),
                        (Some(only), None) | (None, Some(only)) => Some(only),
                        (None, None) => None,
                    }
                }
            }
        }

        let mut next_leaf = 0;
        let rebuilt = rebuild_node(&saved_tree, &spawned_ids, &mut next_leaf)
            .unwrap_or(TerminalSplitNode::Leaf(spawned_ids[0]));
        self.terminal_split_tree = Some(rebuilt);
        self.terminal_focused_pane_id = spawned_ids
            .get(saved.focused_pane.min(spawned_ids.len() - 1))
            .copied()
            .or_else(|| spawned_ids.first().copied());
        self.terminal_pane_fullscreen = saved.fullscreen && spawned_ids.len() > 1;
        self.terminal_visible = saved.visible;
        self.editor_view
            .set_terminal(saved.visible, self.config.terminal.height);
        self.clamp_all_pane_scrolls();
        if saved.visible {
            if saved.focused {
                self.focus_target = FocusTarget::Terminal;
            }
            self.sync_terminal_pty_size();
            self.terminal_wakeup_pending.store(false, Ordering::Release);
        }
    }

    fn save_last_workspace_if_enabled(&self) {
        if self.session_disabled || !self.config.session.save_on_exit {
            return;
        }
        let root = self.workspace_index.root();
        if !root.is_dir() {
            return;
        }
        if let Err(err) = save_last_workspace(root) {
            eprintln!("lumen: failed to save last workspace: {err}");
        }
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
        if let Err(err) = save_last_workspace(&root) {
            eprintln!("lumen: failed to save last workspace: {err}");
        }
    }

    fn open_document_path(&mut self, path: &Path, ensure_top_visible: bool) -> bool {
        if matches!(
            self.workspace_panes.get(&self.workspace_focused_pane_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ) {
            self.choose_workspace_pane_kind(0);
        }
        let Some(active_pane_id) = self.active_code_pane_id() else {
            return false;
        };
        let outgoing_id = self.active_buffer_id();
        let replace_empty_untitled = self
            .buffers
            .get(outgoing_id)
            .is_some_and(|d| d.path().is_none() && d.len_chars() == 0);
        match self.buffers.open_or_focus_with_status(path) {
            Ok((buf_id, already_open)) => {
                if buf_id != outgoing_id {
                    self.save_active_pane_view_state();
                    let (had_tab_in_pane, out_idx) = {
                        let Some(WorkspacePaneKind::Code(pane)) =
                            self.workspace_panes.get_mut(&active_pane_id)
                        else {
                            return false;
                        };
                        let had = pane.tabs.contains(&buf_id);
                        let out_idx = if replace_empty_untitled {
                            if let Some(oi) = pane.tabs.iter().position(|&id| id == outgoing_id) {
                                if had {
                                    pane.open_or_focus_tab(buf_id);
                                    pane.close_tab(oi);
                                } else {
                                    pane.tabs[oi] = buf_id;
                                    pane.active_tab = oi;
                                    pane.view_states.remove(&outgoing_id);
                                }
                                Some(oi)
                            } else {
                                pane.open_or_focus_tab(buf_id);
                                None
                            }
                        } else {
                            pane.open_or_focus_tab(buf_id);
                            None
                        };
                        (had, out_idx)
                    };
                    if out_idx.is_some() && !self.is_buffer_open_anywhere(outgoing_id) {
                        self.remove_git_diff_state(outgoing_id);
                        self.on_buffer_closed(outgoing_id);
                        self.buffers.close_buffer(outgoing_id);
                    }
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
                        let lang_id = if doc.language() != lumen_core::Language::PlainText {
                            language_id_for_language(doc.language())
                        } else {
                            language_id_for_path(new_path)
                        };
                        self.lsp_manager
                            .route_did_open(new_path, lang_id, &doc.text());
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
                let active_id = self.active_buffer_id();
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
                let has_path = self
                    .buffers
                    .get(active_id)
                    .and_then(Document::path)
                    .is_some();
                if !has_path {
                    self.open_save_as_input(active_id, false, false, None);
                    return;
                }
                self.save_buffer_with_note(active_id, None);
            }
            CommandId::FileSaveAs => {
                self.dismiss_lsp_popups();
                let active_id = self.active_buffer_id();
                self.open_save_as_input(active_id, false, false, None);
            }
            CommandId::FileOpenFolder => {
                self.dismiss_lsp_popups();
                self.open_folder_input();
            }
            CommandId::FileNewFolder => {
                self.dismiss_lsp_popups();
                self.open_new_folder_inline_input();
            }
            CommandId::WorkspaceAddFolder => {
                self.dismiss_lsp_popups();
                self.open_add_folder_input();
            }
            CommandId::FileNewTab => {
                self.new_untitled_tab();
                self.focus_target = FocusTarget::Editor;
            }
            CommandId::FileCloseTab => {
                self.request_close_active_tab();
            }
            CommandId::FileQuickOpen => {
                self.update_palette_rows_limit();
                self.palette
                    .open(PaletteMode::Files, &mut self.workspace_index);
            }
            CommandId::FileCopyPath => {
                self.copy_focused_file_path();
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
                let buf_id = self.active_buffer_id();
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
                            | FocusTarget::SidebarProjects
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
            CommandId::ViewToggleWordWrap => {
                let next = !self.editor_view.word_wrap();
                self.editor_view.set_word_wrap(next);
                let msg = if next {
                    "Word wrap: On"
                } else {
                    "Word wrap: Off"
                };
                self.set_status_flash(msg, Duration::from_secs(2));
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
            CommandId::ViewToggleFullscreen => {
                self.toggle_fullscreen();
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
                if let Some(doc) = self.buffers.get(self.active_buffer_id())
                    && let Some(path) = doc.path()
                {
                    let (line, col) = doc.line_col();
                    let path_buf = path.to_path_buf();
                    if let Some(kind) = server_kind_for_path(&path_buf) {
                        let request_id = self.lsp_manager.route_definition(&path_buf, line, col);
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
                let state = if self.config.editor.format_on_save {
                    "on"
                } else {
                    "off"
                };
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
                if self.effective_focus() == FocusTarget::WorkspaceTerminal {
                    if let Some(pane) = self.focused_workspace_terminal_mut() {
                        pane.session.clear();
                        pane.selection.clear();
                    }
                } else if let Some(pane) = self.focused_terminal_pane_mut() {
                    pane.session.clear();
                    pane.selection.clear();
                }
            }
            CommandId::TerminalSplitRight => {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.split_terminal_pane(TerminalSplitAxis::Right);
                } else {
                    self.split_workspace_pane(SplitAxis::Vertical);
                }
            }
            CommandId::TerminalSplitDown => {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.split_terminal_pane(TerminalSplitAxis::Down);
                } else {
                    self.split_workspace_pane(SplitAxis::Horizontal);
                }
            }
            CommandId::TerminalClosePane => {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.close_focused_terminal_pane();
                } else {
                    let _ = self.close_active_pane();
                }
            }
            CommandId::TerminalFocusNextPane => {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.focus_terminal_pane_offset(1);
                } else {
                    let _ = self.focus_workspace_pane_offset(1);
                }
            }
            CommandId::TerminalFocusPrevPane => {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.focus_terminal_pane_offset(-1);
                } else {
                    let _ = self.focus_workspace_pane_offset(-1);
                }
            }
            CommandId::TerminalSetShellPath => {
                self.open_terminal_shell_input();
            }
            CommandId::TerminalResetShellPath => {
                self.config.terminal.shell.clear();
                self.global_config.terminal.shell.clear();
                self.persist_config_if_safe();
                self.set_status_flash(
                    "Terminal shell reset to system default (restart terminal to apply)",
                    Duration::from_secs(4),
                );
                self.request_redraw();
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
                    let active_buf = self.active_buffer_id();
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
                    let active_buf = self.active_buffer_id();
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
            CommandId::ConfigOpenWorkspace => {
                let ws_root = self.workspace_index.root().to_path_buf();
                match lumen_core::ensure_default_workspace_config_file(&ws_root) {
                    Ok((path, _)) => {
                        if self.open_document_path(&path, true) {
                            self.focus_target = FocusTarget::Editor;
                        }
                    }
                    Err(err) => {
                        self.set_error_flash(
                            format!("Workspace config open failed: {err}"),
                            Duration::from_secs(5),
                        );
                    }
                }
            }
            CommandId::ConfigInitWorkspace => {
                let ws_root = self.workspace_index.root().to_path_buf();
                match lumen_core::ensure_default_workspace_config_file(&ws_root) {
                    Ok((path, created)) => {
                        let msg = if created {
                            "Created .lumen/config.toml"
                        } else {
                            ".lumen/config.toml already exists"
                        };
                        self.set_status_flash(msg, Duration::from_secs(4));
                        if self.open_document_path(&path, true) {
                            self.focus_target = FocusTarget::Editor;
                        }
                    }
                    Err(err) => {
                        self.set_error_flash(
                            format!("Workspace config init failed: {err}"),
                            Duration::from_secs(5),
                        );
                    }
                }
            }
            CommandId::WorkspaceTrust => {
                self.set_workspace_trust(true);
            }
            CommandId::WorkspaceUntrust => {
                self.set_workspace_trust(false);
            }
            CommandId::ConfigOpenKeybindings => {
                if let Some(path) = self.effective_keybindings_path() {
                    match lumen_core::ensure_default_keybindings_file(&path) {
                        Ok(_) => {
                            if self.open_document_path(&path, true) {
                                self.focus_target = FocusTarget::Editor;
                            }
                        }
                        Err(err) => {
                            self.set_error_flash(
                                format!("Keybindings open failed: {err}"),
                                Duration::from_secs(5),
                            );
                        }
                    }
                }
            }
            CommandId::ConfigReloadKeybindings => {
                self.reload_and_apply_keybindings();
            }
            CommandId::ConfigShowKeybindingWarnings => {
                if self.keymap_warnings.is_empty() {
                    self.set_status_flash("Keybindings: OK (0 warnings)", Duration::from_secs(4));
                } else {
                    let count = self.keymap_warnings.len();
                    let first = self.keymap_warnings[0].to_string();
                    let msg = if count == 1 {
                        format!("Keybindings: {first}")
                    } else {
                        format!("Keybindings ({count} warnings): {first}")
                    };
                    self.set_error_flash(msg, Duration::from_secs(6));
                }
            }
            CommandId::ThemeSelectColorTheme => {
                self.theme_preview_backup = Some(self.resolved_theme);
                self.dismiss_lsp_popups();
                self.update_palette_rows_limit();
                self.palette
                    .open(PaletteMode::Themes, &mut self.workspace_index);
            }
            CommandId::HelpShowKeybindings => {
                self.open_keybindings_cheatsheet();
            }
            CommandId::AppQuit => {
                let _ = self.request_quit();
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

        // Modal overlays capture keyboard input before global shortcuts or editor/terminal.
        if self.confirm_modal.is_some() {
            return self.handle_confirm_modal_key(logical_key);
        }
        if self.path_input.is_some() {
            return self.handle_path_input_key(logical_key, text);
        }

        // Ctrl+Shift+S opens Save As.
        if self.modifiers.control_key()
            && self.modifiers.shift_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && let Key::Character(ch) = logical_key
            && ch.eq_ignore_ascii_case("s")
        {
            self.execute_command(CommandId::FileSaveAs);
            return true;
        }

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
            && (matches!(logical_key, Key::Character(ch) if ch.eq_ignore_ascii_case("p"))
                || matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyP))))
        {
            self.dismiss_lsp_popups();
            self.update_palette_rows_limit();
            self.palette
                .toggle_mode(PaletteMode::Commands, &mut self.workspace_index);
            return true;
        }

        // 0b2. Ctrl+Shift+R (Split Right) and Ctrl+Shift+D (Split Down) work from
        // anywhere when no overlay is open, splitting the active pane in the main workspace
        // (or in the bottom terminal drawer if the bottom drawer is focused).
        if !self.palette.is_open()
            && !self.search_overlay.is_open()
            && self.modifiers.control_key()
            && self.modifiers.shift_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            if matches!(logical_key, Key::Character(ch) if ch.eq_ignore_ascii_case("r"))
                || matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyR)))
            {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.split_terminal_pane(TerminalSplitAxis::Right);
                } else {
                    self.split_workspace_pane(SplitAxis::Vertical);
                }
                return true;
            }
            if matches!(logical_key, Key::Character(ch) if ch.eq_ignore_ascii_case("d"))
                || matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyD)))
            {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.split_terminal_pane(TerminalSplitAxis::Down);
                } else {
                    self.split_workspace_pane(SplitAxis::Horizontal);
                }
                return true;
            }
        }

        // 0b2b. Ctrl+1..9 focuses split pane by 1-based number (matches Tern).
        // When the bottom terminal drawer is focused, switches terminal drawer panes;
        // otherwise switches main workspace split panes (Code, Terminal, or Chooser).
        if !self.palette.is_open()
            && !self.search_overlay.is_open()
            && self.modifiers.control_key()
            && !self.modifiers.shift_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
        {
            let digit = match physical_key {
                Some(PhysicalKey::Code(KeyCode::Digit1 | KeyCode::Numpad1)) => Some(1usize),
                Some(PhysicalKey::Code(KeyCode::Digit2 | KeyCode::Numpad2)) => Some(2),
                Some(PhysicalKey::Code(KeyCode::Digit3 | KeyCode::Numpad3)) => Some(3),
                Some(PhysicalKey::Code(KeyCode::Digit4 | KeyCode::Numpad4)) => Some(4),
                Some(PhysicalKey::Code(KeyCode::Digit5 | KeyCode::Numpad5)) => Some(5),
                Some(PhysicalKey::Code(KeyCode::Digit6 | KeyCode::Numpad6)) => Some(6),
                Some(PhysicalKey::Code(KeyCode::Digit7 | KeyCode::Numpad7)) => Some(7),
                Some(PhysicalKey::Code(KeyCode::Digit8 | KeyCode::Numpad8)) => Some(8),
                Some(PhysicalKey::Code(KeyCode::Digit9 | KeyCode::Numpad9)) => Some(9),
                _ => match logical_key {
                    Key::Character(ch) if ch.len() == 1 => {
                        let b = ch.as_bytes()[0];
                        if (b'1'..=b'9').contains(&b) {
                            Some((b - b'0') as usize)
                        } else {
                            None
                        }
                    }
                    _ => None,
                },
            };
            if let Some(num) = digit {
                if self.effective_focus() == FocusTarget::Terminal {
                    self.focus_terminal_pane_number(num);
                } else {
                    self.focus_workspace_pane_number(num);
                }
                return true;
            }
        }

        // 0b3. PaneChooser focus isolation (empty split pane waiting for 1 Code / 2 Terminal).
        if self.effective_focus() == FocusTarget::PaneChooser {
            let ctrl = self.modifiers.control_key();
            let shift = self.modifiers.shift_key();
            let alt = self.modifiers.alt_key();
            let super_key = self.modifiers.super_key();

            if !ctrl && !alt && !super_key {
                if matches!(logical_key, Key::Character(ch) if ch.as_str() == "1")
                    || matches!(
                        physical_key,
                        Some(PhysicalKey::Code(KeyCode::Digit1 | KeyCode::Numpad1))
                    )
                {
                    return self.choose_workspace_pane_kind(0);
                }
                if matches!(logical_key, Key::Character(ch) if ch.as_str() == "2")
                    || matches!(
                        physical_key,
                        Some(PhysicalKey::Code(KeyCode::Digit2 | KeyCode::Numpad2))
                    )
                {
                    return self.choose_workspace_pane_kind(1);
                }
                match logical_key {
                    Key::Named(NamedKey::ArrowUp | NamedKey::ArrowLeft) => {
                        if let Some(WorkspacePaneKind::Chooser { selected_index, .. }) = self
                            .workspace_panes
                            .get_mut(&self.workspace_focused_pane_id)
                        {
                            *selected_index = 0;
                        }
                        return true;
                    }
                    Key::Named(NamedKey::ArrowDown | NamedKey::ArrowRight) => {
                        if let Some(WorkspacePaneKind::Chooser { selected_index, .. }) = self
                            .workspace_panes
                            .get_mut(&self.workspace_focused_pane_id)
                        {
                            *selected_index = 1;
                        }
                        return true;
                    }
                    Key::Named(NamedKey::Tab) => {
                        if let Some(WorkspacePaneKind::Chooser { selected_index, .. }) = self
                            .workspace_panes
                            .get_mut(&self.workspace_focused_pane_id)
                        {
                            *selected_index = 1 - (*selected_index).min(1);
                        }
                        return true;
                    }
                    Key::Named(NamedKey::Enter | NamedKey::Space) => {
                        let choice = match self.workspace_panes.get(&self.workspace_focused_pane_id)
                        {
                            Some(WorkspacePaneKind::Chooser { selected_index, .. }) => {
                                *selected_index
                            }
                            _ => 0,
                        };
                        return self.choose_workspace_pane_kind(choice);
                    }
                    Key::Named(NamedKey::Escape) => {
                        return self.close_active_pane();
                    }
                    _ => {}
                }
            }
            if ctrl && shift && !alt && !super_key {
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyW)))
                    || matches!(logical_key, Key::Character(ch) if ch.eq_ignore_ascii_case("w"))
                {
                    return self.close_active_pane_or_quit();
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::BracketRight)))
                    || matches!(logical_key, Key::Character(ch) if ch.as_str() == "]" || ch.as_str() == "}")
                {
                    return self.focus_workspace_pane_offset(1);
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::BracketLeft)))
                    || matches!(logical_key, Key::Character(ch) if ch.as_str() == "[" || ch.as_str() == "{")
                {
                    return self.focus_workspace_pane_offset(-1);
                }
            }
            return true;
        }

        // 0c. Terminal focus isolation (evaluated BEFORE global editor shortcuts).
        // Mirrors Tern's controls: splits, pane focus, fullscreen, zoom, copy/paste,
        // Shift scrollback, and Ctrl+Shift word selection.
        let eff_focus = self.effective_focus();
        if eff_focus == FocusTarget::Terminal || eff_focus == FocusTarget::WorkspaceTerminal {
            let in_workspace = eff_focus == FocusTarget::WorkspaceTerminal;
            let ctrl = self.modifiers.control_key();
            let shift = self.modifiers.shift_key();
            let alt = self.modifiers.alt_key();
            let super_key = self.modifiers.super_key();

            // F11 toggles fullscreen for the focused terminal pane (Tern) when multiple panes exist;
            // otherwise it toggles full screen for the application window.
            if !ctrl
                && !shift
                && !alt
                && !super_key
                && matches!(logical_key, Key::Named(NamedKey::F11))
            {
                if !in_workspace && self.terminal_panes.len() > 1 {
                    self.terminal_pane_fullscreen = !self.terminal_pane_fullscreen;
                    self.sync_terminal_pty_size();
                } else {
                    self.execute_command(CommandId::ViewToggleFullscreen);
                }
                return true;
            }

            // Font zoom: Ctrl+= / Ctrl++ (in), Ctrl+- (out), Ctrl+0 (reset) (Tern).
            if ctrl && !alt && !super_key {
                if matches!(logical_key, Key::Character(ch) if ch.as_str() == "=" || ch.as_str() == "+")
                    || matches!(
                        physical_key,
                        Some(PhysicalKey::Code(KeyCode::Equal | KeyCode::NumpadAdd))
                    )
                {
                    self.zoom_terminal_font(1.0);
                    return true;
                }
                if !shift
                    && (matches!(logical_key, Key::Character(ch) if ch.as_str() == "-")
                        || matches!(
                            physical_key,
                            Some(PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract))
                        ))
                {
                    self.zoom_terminal_font(-1.0);
                    return true;
                }
                if !shift
                    && (matches!(logical_key, Key::Character(ch) if ch.as_str() == "0")
                        || matches!(
                            physical_key,
                            Some(PhysicalKey::Code(KeyCode::Digit0 | KeyCode::Numpad0))
                        ))
                {
                    self.zoom_terminal_font(0.0);
                    return true;
                }
            }

            // Ctrl+Shift shortcuts (Tern).
            if ctrl && shift && !alt && !super_key {
                let phys_digit = match physical_key {
                    Some(PhysicalKey::Code(KeyCode::Digit1)) => Some(1usize),
                    Some(PhysicalKey::Code(KeyCode::Digit2)) => Some(2),
                    Some(PhysicalKey::Code(KeyCode::Digit3)) => Some(3),
                    Some(PhysicalKey::Code(KeyCode::Digit4)) => Some(4),
                    Some(PhysicalKey::Code(KeyCode::Digit5)) => Some(5),
                    Some(PhysicalKey::Code(KeyCode::Digit6)) => Some(6),
                    Some(PhysicalKey::Code(KeyCode::Digit7)) => Some(7),
                    Some(PhysicalKey::Code(KeyCode::Digit8)) => Some(8),
                    Some(PhysicalKey::Code(KeyCode::Digit9)) => Some(9),
                    _ => None,
                };
                if let Some(num) = phys_digit {
                    if in_workspace {
                        self.focus_workspace_pane_number(num);
                    } else {
                        self.focus_terminal_pane_number(num);
                    }
                    return true;
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::BracketRight))) {
                    if in_workspace {
                        self.focus_workspace_pane_offset(1);
                    } else {
                        self.focus_terminal_pane_offset(1);
                    }
                    return true;
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::BracketLeft))) {
                    if in_workspace {
                        self.focus_workspace_pane_offset(-1);
                    } else {
                        self.focus_terminal_pane_offset(-1);
                    }
                    return true;
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyC))) {
                    let copied = if let Some(pane) = self.active_terminal_pane_mut() {
                        let text = pane
                            .selection
                            .normalized_range()
                            .map(|range| {
                                let snap = pane.session.snapshot_visible_rows();
                                TerminalSelection::extract_selected_text(&snap, range)
                            })
                            .unwrap_or_default();
                        pane.selection.clear();
                        if text.is_empty() { None } else { Some(text) }
                    } else {
                        None
                    };
                    if let Some(selected) = copied {
                        self.clipboard_set_text(&selected);
                    }
                    return true;
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyV))) {
                    self.paste_into_focused_terminal();
                    return true;
                }
                if matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyW))) {
                    if in_workspace {
                        self.close_active_pane_or_quit();
                    } else {
                        self.close_focused_terminal_pane();
                    }
                    return true;
                }
                if let Key::Character(ch) = logical_key {
                    let s = ch.as_str();
                    if s.eq_ignore_ascii_case("c") {
                        let copied = if let Some(pane) = self.active_terminal_pane_mut() {
                            let text = pane
                                .selection
                                .normalized_range()
                                .map(|range| {
                                    let snap = pane.session.snapshot_visible_rows();
                                    TerminalSelection::extract_selected_text(&snap, range)
                                })
                                .unwrap_or_default();
                            pane.selection.clear();
                            if text.is_empty() { None } else { Some(text) }
                        } else {
                            None
                        };
                        if let Some(selected) = copied {
                            self.clipboard_set_text(&selected);
                        }
                        return true;
                    }
                    if s.eq_ignore_ascii_case("v") {
                        self.paste_into_focused_terminal();
                        return true;
                    }
                    if s.eq_ignore_ascii_case("r") {
                        if in_workspace {
                            self.split_workspace_pane(SplitAxis::Vertical);
                        } else {
                            self.split_terminal_pane(TerminalSplitAxis::Right);
                        }
                        return true;
                    }
                    if s.eq_ignore_ascii_case("d") {
                        if in_workspace {
                            self.split_workspace_pane(SplitAxis::Horizontal);
                        } else {
                            self.split_terminal_pane(TerminalSplitAxis::Down);
                        }
                        return true;
                    }
                    if s.eq_ignore_ascii_case("w") {
                        if in_workspace {
                            self.close_active_pane_or_quit();
                        } else {
                            self.close_focused_terminal_pane();
                        }
                        return true;
                    }
                    if s == "]" || s == "}" {
                        if in_workspace {
                            self.focus_workspace_pane_offset(1);
                        } else {
                            self.focus_terminal_pane_offset(1);
                        }
                        return true;
                    }
                    if s == "[" || s == "{" {
                        if in_workspace {
                            self.focus_workspace_pane_offset(-1);
                        } else {
                            self.focus_terminal_pane_offset(-1);
                        }
                        return true;
                    }
                    if let Some(num) = s.chars().next().and_then(|c| match c {
                        '1' | '!' => Some(1),
                        '2' | '@' => Some(2),
                        '3' | '#' => Some(3),
                        '4' | '$' => Some(4),
                        '5' | '%' => Some(5),
                        '6' | '^' => Some(6),
                        '7' | '&' => Some(7),
                        '8' | '*' => Some(8),
                        '9' | '(' => Some(9),
                        _ => None,
                    }) {
                        if in_workspace {
                            self.focus_workspace_pane_number(num);
                        } else {
                            self.focus_terminal_pane_number(num);
                        }
                        return true;
                    }
                }
                // Ctrl+Shift+Left/Right: word-by-word selection with copy-on-select (Tern).
                let word_dir = match logical_key {
                    Key::Named(NamedKey::ArrowRight) => Some(1isize),
                    Key::Named(NamedKey::ArrowLeft) => Some(-1isize),
                    _ => None,
                };
                if let Some(dir) = word_dir {
                    let copied = if let Some(pane) = self.active_terminal_pane_mut() {
                        let snap = pane.session.snapshot_visible_rows();
                        if snap.alternate_screen || snap.rows == 0 || snap.cols == 0 {
                            None
                        } else {
                            let anchor = pane.selection.anchor().unwrap_or((
                                snap.cursor.row.min(snap.rows - 1),
                                snap.cursor.col.min(snap.cols - 1),
                            ));
                            let cur = pane.selection.cursor().unwrap_or(anchor);
                            let next = word_edge(&snap, cur, dir);
                            if dir < 0 && next == anchor {
                                pane.selection.clear();
                                Some(String::new())
                            } else {
                                pane.selection.set_range(anchor, next);
                                let text = pane
                                    .selection
                                    .normalized_range()
                                    .map(|range| {
                                        TerminalSelection::extract_selected_text(&snap, range)
                                    })
                                    .unwrap_or_default();
                                if text.trim().is_empty() {
                                    pane.selection.clear();
                                    Some(String::new())
                                } else {
                                    Some(text)
                                }
                            }
                        }
                    } else {
                        None
                    };
                    if let Some(selected) = copied {
                        if !selected.is_empty() {
                            self.clipboard_set_text(&selected);
                        }
                        return true;
                    }
                }
            }

            // Plain Ctrl+V paste (Tern).
            if ctrl
                && !shift
                && !alt
                && !super_key
                && (matches!(logical_key, Key::Character(ch) if ch.eq_ignore_ascii_case("v"))
                    || matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyV))))
            {
                self.paste_into_focused_terminal();
                return true;
            }

            // Shift+PageUp / PageDown / Home / End scrollback scrolling (Tern).
            if shift && !ctrl && !alt && !super_key {
                let handled = if let Some(pane) = self.active_terminal_pane_mut() {
                    let snap = pane.session.snapshot_visible_rows();
                    if snap.alternate_screen {
                        false
                    } else {
                        match logical_key {
                            Key::Named(NamedKey::PageUp) => {
                                pane.session.scroll_by(snap.rows as isize);
                                true
                            }
                            Key::Named(NamedKey::PageDown) => {
                                pane.session.scroll_by(-(snap.rows as isize));
                                true
                            }
                            Key::Named(NamedKey::Home) => {
                                pane.session.scroll_by(isize::MAX / 2);
                                true
                            }
                            Key::Named(NamedKey::End) => {
                                pane.session.reset_scrollback();
                                true
                            }
                            _ => false,
                        }
                    }
                } else {
                    false
                };
                if handled {
                    return true;
                }
            }

            let modifiers = self.modifiers;
            if let Some(pane) = self.active_terminal_pane_mut() {
                let mode = pane.session.input_modes();
                if let Some(bytes) =
                    winit_key_to_term_bytes(logical_key, physical_key, text, modifiers, mode)
                {
                    let _ = pane.session.write_bytes(&bytes);
                    pane.session.reset_scrollback();
                    pane.selection.clear();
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

        // 0d. Ctrl+Alt+W / Ctrl+Shift+W: Close active split pane regardless of pane kind.
        // When only one workspace pane remains, Ctrl+Shift+W requests quitting the program.
        if self.modifiers.control_key()
            && !self.modifiers.super_key()
            && ((self.modifiers.alt_key() && !self.modifiers.shift_key())
                || (self.modifiers.shift_key() && !self.modifiers.alt_key()))
            && (matches!(physical_key, Some(PhysicalKey::Code(KeyCode::KeyW)))
                || matches!(logical_key, Key::Character(ch) if ch.eq_ignore_ascii_case("w")))
        {
            if self.modifiers.shift_key() {
                return self.close_active_pane_or_quit();
            }
            return self.close_active_pane();
        }

        // 0d. Dynamic keymap dispatch for non-terminal, non-palette, non-rename contexts.
        if !self.palette.is_open()
            && !self.rename_popup.is_visible()
            && let Some(chord) = winit_key_to_chord(logical_key, physical_key, self.modifiers)
            && (chord.ctrl
                || chord.alt
                || chord.super_key
                || matches!(chord.key, lumen_core::KeyToken::F(_)))
            && let Some(cmd) = self.keymap.lookup(chord, self.active_key_context())
        {
            self.execute_command(cmd);
            return true;
        }

        // 1. Global Ctrl shortcuts (!Alt && !Super) when no modal popup owns text input.
        if !self.palette.is_open()
            && !self.rename_popup.is_visible()
            && self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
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

            return self.apply_palette_action(action, prev_mode);
        }

        // 3. Global Tab & File shortcuts (Ctrl held, !Alt && !Super, !rename_popup && !search_overlay).
        if !self.rename_popup.is_visible()
            && !self.search_overlay.is_open()
            && self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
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
                    let active_buf = self.active_buffer_id();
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

            let active_buf = self.active_buffer_id();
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
                Key::Named(NamedKey::ArrowLeft) => {
                    return self.search_overlay.move_cursor_left();
                }
                Key::Named(NamedKey::ArrowRight) => {
                    return self.search_overlay.move_cursor_right();
                }
                Key::Named(NamedKey::Home) => {
                    return self.search_overlay.move_cursor_home();
                }
                Key::Named(NamedKey::End) => {
                    return self.search_overlay.move_cursor_end();
                }
                Key::Named(NamedKey::Delete) => {
                    let action = self
                        .buffers
                        .get(active_buf)
                        .map_or(SearchOverlayAction::None, |doc| {
                            self.search_overlay.handle_delete(doc)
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

        // 5b. Sidebar Projects focus isolation.
        if self.focus_target == FocusTarget::SidebarProjects {
            if self.modifiers.control_key()
                || self.modifiers.alt_key()
                || self.modifiers.super_key()
            {
                return false;
            }
            let len = self.project_store.len();
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => {
                    if self.projects_panel.move_up(len) {
                        let vis = self.projects_visible_rows();
                        self.projects_panel.ensure_selected_visible(len, vis);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if self.projects_panel.move_down(len) {
                        let vis = self.projects_visible_rows();
                        self.projects_panel.ensure_selected_visible(len, vis);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::Enter) => {
                    if len == 0 {
                        self.prompt_save_current_project();
                        return true;
                    }
                    let idx = self.projects_panel.selected_index().min(len - 1);
                    if let Some(proj) = self.project_store.projects().get(idx).cloned() {
                        self.request_switch_workspace(proj.path);
                        return true;
                    }
                    return false;
                }
                Key::Named(NamedKey::Delete) => {
                    if len > 0 {
                        let idx = self.projects_panel.selected_index().min(len - 1);
                        self.delete_saved_project(idx);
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
                Key::Named(NamedKey::ArrowLeft) => {
                    return self.project_search.move_cursor_left();
                }
                Key::Named(NamedKey::ArrowRight) => {
                    return self.project_search.move_cursor_right();
                }
                Key::Named(NamedKey::Home) => {
                    return self.project_search.move_cursor_home();
                }
                Key::Named(NamedKey::End) => {
                    return self.project_search.move_cursor_end();
                }
                Key::Named(NamedKey::Delete) => {
                    if self.project_search.handle_delete() == ProjectSearchAction::TriggerSearch {
                        self.trigger_project_search();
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
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                    match self.project_search.activate_selected() {
                        ProjectSearchAction::OpenHit {
                            path,
                            line,
                            col_start,
                            col_end,
                        } => {
                            self.jump_to_project_hit(&path, line, col_start, col_end);
                            return true;
                        }
                        ProjectSearchAction::Redraw => return true,
                        _ => return false,
                    }
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    if let Some(group_idx) = self.project_search.selected_header_group_idx() {
                        return self.project_search.set_group_collapsed(group_idx, true);
                    }
                    return false;
                }
                Key::Named(NamedKey::ArrowRight) => {
                    if let Some(group_idx) = self.project_search.selected_header_group_idx() {
                        return self.project_search.set_group_collapsed(group_idx, false);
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
            && self.code_action_popup.buffer_id == Some(self.active_buffer_id())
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

        // F12: Go-to-Definition.
        if !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key()
            && !self.modifiers.shift_key()
            && matches!(logical_key, Key::Named(NamedKey::F12))
        {
            self.execute_command(CommandId::LspGoToDefinition);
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
                    (changed, changed)
                }
                Key::Named(NamedKey::Delete) => {
                    let changed = doc.has_selection() || doc.cursor_char() < doc.len_chars();
                    doc.delete();
                    (changed, changed)
                }
                Key::Named(NamedKey::ArrowLeft) => (
                    selection_changed_by(doc, |d| d.move_left_with_selection(extend)),
                    false,
                ),
                Key::Named(NamedKey::ArrowRight) => (
                    selection_changed_by(doc, |d| d.move_right_with_selection(extend)),
                    false,
                ),
                Key::Named(NamedKey::ArrowUp) => (
                    selection_changed_by(doc, |d| d.move_up_with_selection(extend)),
                    false,
                ),
                Key::Named(NamedKey::ArrowDown) => (
                    selection_changed_by(doc, |d| d.move_down_with_selection(extend)),
                    false,
                ),
                Key::Named(NamedKey::Home) => (
                    selection_changed_by(doc, |d| d.move_home_with_selection(extend)),
                    false,
                ),
                Key::Named(NamedKey::End) => (
                    selection_changed_by(doc, |d| d.move_end_with_selection(extend)),
                    false,
                ),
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
        // UX-003: Block hover/drag updates behind modal dialogs.
        if self.confirm_modal.is_some() || self.path_input.is_some() {
            return false;
        }
        if self.sidebar_resizing {
            let scale = self.editor_view.scale_factor_f32().max(0.1);
            let new_width_logical = (x as f32 / scale).clamp(
                lumen_ui::sidebar::SIDEBAR_MIN_WIDTH_LOGICAL,
                lumen_ui::sidebar::SIDEBAR_MAX_WIDTH_LOGICAL,
            );
            if self.config.ui.sidebar_width == new_width_logical {
                return false;
            }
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
                if self.config.terminal.height == new_h {
                    return false;
                }
                self.config.terminal.height = new_h;
                self.editor_view.set_terminal(true, new_h);
                self.clamp_all_pane_scrolls();
                self.sync_terminal_pty_size();
                return true;
            }
            return false;
        }
        // UX-012: Internal multi-terminal split divider drag resizing (pixel-delta gated).
        if let Some((path, axis, container)) = self.terminal_split_drag.clone() {
            let (pos_px, new_ratio) = match axis {
                TerminalSplitAxis::Right => {
                    let usable = (container[2] - 1.0).max(1.0);
                    let r = ((x as f32 - container[0]) / usable).clamp(0.15, 0.85);
                    ((container[0] + (usable * r).round()).round() as i32, r)
                }
                TerminalSplitAxis::Down => {
                    let usable = (container[3] - 1.0).max(1.0);
                    let r = ((y as f32 - container[1]) / usable).clamp(0.15, 0.85);
                    ((container[1] + (usable * r).round()).round() as i32, r)
                }
            };
            if self.last_terminal_divider_pos_px == Some(pos_px) {
                return false;
            }
            self.last_terminal_divider_pos_px = Some(pos_px);
            if let Some(ref mut tree) = self.terminal_split_tree
                && tree.set_ratio_at_path(&path, new_ratio)
            {
                self.sync_terminal_pty_size();
                return true;
            }
            return false;
        }
        if let Some(drag) = self.editor_hscrollbar_drag {
            let scale = self.current_layout_metrics().scale_factor;
            let xf = x as f32;
            if let Some(pane_rect) = self.code_pane_rect_for_id(drag.pane_id) {
                let doc = self.active_doc();
                let max_scroll_x = max_scroll_x_logical_for_pane(
                    doc,
                    &pane_rect,
                    scale,
                    self.editor_view.mono_cell_width_logical(),
                    self.editor_view.word_wrap(),
                );
                let cur_scroll_x = self
                    .editor_scroll_x_by_pane
                    .get(&drag.pane_id)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, max_scroll_x);
                if let Some(hsb) = EditorHScrollbarLayout::compute(
                    pane_rect.editor,
                    cur_scroll_x,
                    max_scroll_x,
                    scale,
                ) {
                    let new_scroll_x = hsb.scroll_x_for_thumb_left(xf - drag.thumb_grab_offset_px);
                    if (new_scroll_x - cur_scroll_x).abs() > 0.01 {
                        self.editor_scroll_x_by_pane
                            .insert(drag.pane_id, new_scroll_x);
                        return true;
                    }
                }
            }
            return false;
        }
        if let Some(drag) = self.editor_scrollbar_drag {
            let scale = self.current_layout_metrics().scale_factor;
            let yf = y as f32;
            if let Some(pane_rect) = self.code_pane_rect_for_id(drag.pane_id) {
                let total_lines = self.active_doc().len_lines();
                let max_scroll = self.editor_view.max_scroll_logical_for_height(
                    self.editor_view.editor_height_logical_for_pane(&pane_rect),
                    total_lines,
                );
                let cur_scroll = self.get_active_scroll_y();
                if let Some(sb) =
                    EditorScrollbarLayout::compute(pane_rect.editor, cur_scroll, max_scroll, scale)
                {
                    let new_scroll = sb.scroll_y_for_thumb_top(yf - drag.thumb_grab_offset_px);
                    if (new_scroll - cur_scroll).abs() > 0.01 {
                        self.set_active_scroll_y(new_scroll);
                        return true;
                    }
                }
            }
            return false;
        }
        if let Some(drag) = self.terminal_scrollbar_drag {
            let scale = self.current_layout_metrics().scale_factor;
            let yf = y as f32;
            if drag.is_workspace {
                let (leaves, _) = self.workspace_layout_computed();
                if let Some(leaf) = leaves.iter().find(|l| l.pane_id == drag.pane_id) {
                    let grid = self.workspace_terminal_grid_for_pane(leaf.rect_px);
                    if let Some(WorkspacePaneKind::Terminal(pane)) =
                        self.workspace_panes.get(&drag.pane_id)
                    {
                        let snap = pane.session.snapshot_visible_rows();
                        if let Some(sb) = TerminalScrollbarLayout::compute(
                            grid.body_rect_px,
                            snap.scrollback_len,
                            snap.scrollback_offset,
                            snap.rows as usize,
                            scale,
                        ) {
                            let new_offset =
                                sb.scrollback_offset_for_thumb_top(yf - drag.thumb_grab_offset_px);
                            if new_offset != snap.scrollback_offset {
                                pane.session.set_scrollback(new_offset);
                                return true;
                            }
                        }
                    }
                }
            } else if self.terminal_visible {
                let grid = self.terminal_grid_for_pane(drag.pane_id);
                if let Some(pane) = self.terminal_pane_by_id(drag.pane_id) {
                    let snap = pane.session.snapshot_visible_rows();
                    if let Some(sb) = TerminalScrollbarLayout::compute(
                        grid.body_rect_px,
                        snap.scrollback_len,
                        snap.scrollback_offset,
                        snap.rows as usize,
                        scale,
                    ) {
                        let new_offset =
                            sb.scrollback_offset_for_thumb_top(yf - drag.thumb_grab_offset_px);
                        if new_offset != snap.scrollback_offset {
                            pane.session.set_scrollback(new_offset);
                            return true;
                        }
                    }
                }
            }
            return false;
        }
        if self.terminal_selecting && !self.palette.is_open() {
            if self.focus_target == FocusTarget::WorkspaceTerminal {
                let pane_id = self.workspace_focused_pane_id;
                let (leaves, _) = self.workspace_layout_computed();
                if let Some(leaf) = leaves.iter().find(|l| l.pane_id == pane_id) {
                    let grid = self.workspace_terminal_grid_for_pane(leaf.rect_px);
                    let [bx, by, bw, bh] = grid.body_rect_px;
                    if bw > 0.0
                        && bh > 0.0
                        && let Some(WorkspacePaneKind::Terminal(pane)) =
                            self.workspace_panes.get_mut(&pane_id)
                    {
                        let cx = (x as f32).clamp(bx, bx + bw - 0.01);
                        let cy = (y as f32).clamp(by, by + bh - 0.01);
                        if let Some((row, col)) = grid.pixel_to_cell_clamped(cx, cy) {
                            let prev = pane.selection.cursor();
                            if pane.press_cell != Some((row, col)) {
                                pane.drag_moved = true;
                            }
                            pane.selection.update(row, col);
                            return prev != Some((row, col));
                        }
                    }
                }
                return false;
            }
            if self.terminal_visible
                && let Some(pane_id) = self.terminal_focused_pane_id
            {
                let grid = self.terminal_grid_for_pane(pane_id);
                let [bx, by, bw, bh] = grid.body_rect_px;
                if bw > 0.0
                    && bh > 0.0
                    && let Some(pane) = self.terminal_pane_by_id_mut(pane_id)
                {
                    let cx = (x as f32).clamp(bx, bx + bw - 0.01);
                    let cy = (y as f32).clamp(by, by + bh - 0.01);
                    if let Some((row, col)) = grid.pixel_to_cell_clamped(cx, cy) {
                        let prev = pane.selection.cursor();
                        if pane.press_cell != Some((row, col)) {
                            pane.drag_moved = true;
                        }
                        pane.selection.update(row, col);
                        return prev != Some((row, col));
                    }
                }
            }
            return false;
        }
        if self.split_dragging {
            if let Some((path, axis, container)) = self.split_drag_path.clone() {
                let new_ratio = match axis {
                    SplitAxis::Vertical => {
                        if container[2] > 0.0 {
                            ((x as f32 - container[0]) / container[2])
                                .clamp(lumen_core::MIN_SPLIT_RATIO, lumen_core::MAX_SPLIT_RATIO)
                        } else {
                            lumen_core::DEFAULT_SPLIT_RATIO
                        }
                    }
                    SplitAxis::Horizontal => {
                        if container[3] > 0.0 {
                            ((y as f32 - container[1]) / container[3])
                                .clamp(lumen_core::MIN_SPLIT_RATIO, lumen_core::MAX_SPLIT_RATIO)
                        } else {
                            lumen_core::DEFAULT_SPLIT_RATIO
                        }
                    }
                };
                self.workspace_tree.set_ratio_at_path(&path, new_ratio);
                let (_, dividers) = self.workspace_layout_computed();
                let divider_pos_px =
                    dividers
                        .iter()
                        .find(|d| d.path == path)
                        .map(|d| match d.axis {
                            SplitAxis::Vertical => d.line_rect_px[0].round() as i32,
                            SplitAxis::Horizontal => d.line_rect_px[1].round() as i32,
                        });
                if divider_pos_px != self.last_divider_pos_px {
                    self.last_divider_pos_px = divider_pos_px;
                    self.clamp_all_pane_scrolls();
                    self.sync_workspace_terminal_pty_sizes();
                    return true;
                }
            }
            return false;
        }
        if self.mouse_dragging && !self.palette.is_open() {
            let (changed, needs_tick) = self.update_drag_selection_at(x, y, false);
            if needs_tick {
                self.schedule_drag_scroll_tick();
            } else {
                self.cancel_drag_scroll_tick();
            }
            return changed;
        }
        if self.sidebar_resizing
            || self.terminal_resizing
            || self.split_dragging
            || self.terminal_selecting
            || self.terminal_scrollbar_drag.is_some()
            || self.editor_scrollbar_drag.is_some()
            || self.editor_hscrollbar_drag.is_some()
        {
            return false;
        }
        let (next_hover, next_hhover) = {
            let xf = x as f32;
            let yf = y as f32;
            let scale = self.current_layout_metrics().scale_factor;
            let (ws_leaves, _) = self.workspace_layout_computed();
            let v = ws_leaves.iter().find_map(|leaf| {
                let Some(WorkspacePaneKind::Code(code)) = self.workspace_panes.get(&leaf.pane_id)
                else {
                    return None;
                };
                let pane_rect = self.code_pane_rect_for_id(leaf.pane_id)?;
                let buf_id = code.active_buffer_id();
                let doc = self.buffers.get(buf_id)?;
                let max_scroll = self.editor_view.max_scroll_logical_for_height(
                    self.editor_view.editor_height_logical_for_pane(&pane_rect),
                    doc.len_lines(),
                );
                let sb = EditorScrollbarLayout::compute(pane_rect.editor, 0.0, max_scroll, scale)?;
                sb.hit_test_track(xf, yf).then_some(leaf.pane_id)
            });
            let h = ws_leaves.iter().find_map(|leaf| {
                let Some(WorkspacePaneKind::Code(code)) = self.workspace_panes.get(&leaf.pane_id)
                else {
                    return None;
                };
                let pane_rect = self.code_pane_rect_for_id(leaf.pane_id)?;
                let buf_id = code.active_buffer_id();
                let doc = self.buffers.get(buf_id)?;
                let max_scroll_x = max_scroll_x_logical_for_pane(
                    doc,
                    &pane_rect,
                    scale,
                    self.editor_view.mono_cell_width_logical(),
                    self.editor_view.word_wrap(),
                );
                let hsb =
                    EditorHScrollbarLayout::compute(pane_rect.editor, 0.0, max_scroll_x, scale)?;
                hsb.hit_test_track(xf, yf).then_some(leaf.pane_id)
            });
            (v, h)
        };
        let hover_changed = next_hover != self.editor_scrollbar_hover_pane
            || next_hhover != self.editor_hscrollbar_hover_pane;
        self.editor_scrollbar_hover_pane = next_hover;
        self.editor_hscrollbar_hover_pane = next_hhover;
        self.update_hover_target_for_cursor(x, y) || hover_changed
    }

    fn handle_left_mouse_press(&mut self) -> bool {
        let Some((x, y)) = self.cursor_pos_px else {
            return false;
        };
        let metrics = self.current_layout_metrics();

        // UX-003: Block all mouse clicks from passing through Confirm or Path Input modals.
        if self.confirm_modal.is_some() || self.path_input.is_some() {
            return true;
        }

        // Handle clicks inside/outside the Command / Quick-Open Palette.
        if self.palette.is_open() {
            let prev_mode = self.palette.mode();
            let scale = metrics.scale_factor;
            if let Some(layout) =
                self.palette
                    .layout(metrics.screen_w_px, metrics.screen_h_px, scale)
            {
                let [px, py, pw, ph] = layout.panel_rect_px;
                let inside = (x as f32) >= px
                    && (x as f32) < px + pw
                    && (y as f32) >= py
                    && (y as f32) < py + ph;
                if !inside {
                    let action = self.palette.handle_escape();
                    self.apply_palette_action(action, prev_mode);
                    return true;
                }
                let max_rows = PaletteState::max_visible_rows(metrics.screen_h_px, scale);
                if let Some(idx) = self
                    .palette
                    .hit_test_row(&layout, x as f32, y as f32, max_rows)
                {
                    let _ = self.palette.select_index(idx);
                    let action = self.palette.handle_enter();
                    self.apply_palette_action(action, prev_mode);
                }
            }
            return true;
        }

        // UX-004: Intercept clicks inside the in-file Search overlay so they don't move the editor cursor.
        if self.search_overlay.is_open()
            && !self.palette.is_open()
            && let Some(layout) = self.search_overlay.layout(&metrics)
        {
            let [px, py, pw, ph] = layout.panel_rect_px;
            if (x as f32) >= px && (x as f32) < px + pw && (y as f32) >= py && (y as f32) < py + ph
            {
                return true;
            }
        }

        if self.completion_popup.is_visible()
            && let Some(layout) = self.completion_popup_layout_for()
            && let Some(row) = self
                .completion_popup
                .hit_test_row(&layout, x as f32, y as f32)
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
                (x as f32) >= rx && (x as f32) < rx + rw && (y as f32) >= ry && (y as f32) < ry + rh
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
                && let Some(row) = self
                    .code_action_popup
                    .hit_test_row(&layout, x as f32, y as f32)
            {
                let item = self.code_action_popup.select_visible_row(row).cloned();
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

        // 2. Workspace split divider drag.
        let (ws_leaves, ws_dividers) = self.workspace_layout_computed();
        if !self.palette.is_open()
            && let Some(div) = ws_dividers.iter().find(|d| {
                let [hx, hy, hw, hh] = d.hit_rect_px;
                (x as f32) >= hx && (x as f32) < hx + hw && (y as f32) >= hy && (y as f32) < hy + hh
            })
        {
            self.split_dragging = true;
            self.split_drag_path = Some((div.path.clone(), div.axis, div.container_rect_px));
            self.sidebar_resizing = false;
            self.terminal_resizing = false;
            self.terminal_selecting = false;
            self.mouse_dragging = false;
            self.last_divider_pos_px = Some(match div.axis {
                SplitAxis::Vertical => div.line_rect_px[0].round() as i32,
                SplitAxis::Horizontal => div.line_rect_px[1].round() as i32,
            });
            return true;
        }

        // 2b. Terminal pane click (supports split divider drag, split panes, double-click word, triple-click line).
        if !self.palette.is_open() && metrics.contains_terminal(x as f32, y as f32) {
            if !self.terminal_pane_fullscreen
                && let Some(ref tree) = self.terminal_split_tree
            {
                let top_y = metrics.terminal_header_rect_px[1];
                let total_h =
                    (metrics.terminal_rect_px[1] + metrics.terminal_rect_px[3] - top_y).max(0.0);
                let container = [
                    metrics.terminal_rect_px[0],
                    top_y,
                    metrics.terminal_rect_px[2],
                    total_h,
                ];
                let mut term_dividers = Vec::new();
                tree.layout_dividers(container, metrics.scale_factor, &mut term_dividers);
                if let Some(div) = term_dividers.iter().find(|d| {
                    let [hx, hy, hw, hh] = d.hit_rect_px;
                    (x as f32) >= hx
                        && (x as f32) < hx + hw
                        && (y as f32) >= hy
                        && (y as f32) < hy + hh
                }) {
                    self.terminal_split_drag =
                        Some((div.path.clone(), div.axis, div.container_rect_px));
                    self.last_terminal_divider_pos_px = Some(match div.axis {
                        TerminalSplitAxis::Right => div.line_rect_px[0].round() as i32,
                        TerminalSplitAxis::Down => div.line_rect_px[1].round() as i32,
                    });
                    self.sidebar_resizing = false;
                    self.terminal_resizing = false;
                    self.terminal_selecting = false;
                    self.split_dragging = false;
                    self.mouse_dragging = false;
                    return true;
                }
            }
            self.search_overlay.close();
            self.focus_target = FocusTarget::Terminal;
            self.mouse_dragging = false;
            let (layouts, _) = self.terminal_pane_layouts();
            let hit = layouts.into_iter().find(|l| {
                let [px, py, pw, ph] = l.pane_rect_px;
                let xf = x as f32;
                let yf = y as f32;
                xf >= px && xf < px + pw && yf >= py && yf < py + ph
            });
            if let Some(layout) = hit {
                self.terminal_focused_pane_id = Some(layout.pane_id);
                let grid = self.terminal_grid_for_body(layout.body_rect_px);
                let [bx, by, bw, bh] = layout.body_rect_px;
                let xf = x as f32;
                let yf = y as f32;
                let in_body = xf >= bx && xf < bx + bw && yf >= by && yf < by + bh;
                if in_body && let Some(pane) = self.terminal_pane_by_id(layout.pane_id) {
                    let snap = pane.session.snapshot_visible_rows();
                    if let Some(sb) = TerminalScrollbarLayout::compute(
                        grid.body_rect_px,
                        snap.scrollback_len,
                        snap.scrollback_offset,
                        snap.rows as usize,
                        metrics.scale_factor,
                    ) && sb.hit_test_track(xf, yf)
                    {
                        let grab_offset = if sb.hit_test_thumb(xf, yf) {
                            yf - sb.thumb_rect_px[1]
                        } else {
                            let new_offset = sb.scrollback_offset_for_click(yf);
                            pane.session.set_scrollback(new_offset);
                            sb.thumb_rect_px[3] * 0.5
                        };
                        self.terminal_scrollbar_drag = Some(TerminalScrollbarDrag {
                            pane_id: layout.pane_id,
                            is_workspace: false,
                            thumb_grab_offset_px: grab_offset,
                        });
                        self.terminal_selecting = false;
                        return true;
                    }
                }
                if in_body && let Some((row, col)) = grid.pixel_to_cell_clamped(xf, yf) {
                    let now = Instant::now();
                    let copied = if let Some(pane) = self.terminal_pane_by_id_mut(layout.pane_id) {
                        if let Some(prev_t) = pane.last_click_time
                            && now.duration_since(prev_t) < Duration::from_millis(400)
                            && pane.last_click_cell == Some((row, col))
                        {
                            pane.click_count = (pane.click_count % 3) + 1;
                        } else {
                            pane.click_count = 1;
                        }
                        pane.last_click_time = Some(now);
                        pane.last_click_cell = Some((row, col));
                        pane.press_cell = Some((row, col));
                        pane.drag_moved = false;
                        match pane.click_count {
                            2 => {
                                let snap = pane.session.snapshot_visible_rows();
                                let (start, end) = find_word_bounds(&snap, row, col);
                                pane.selection.set_range(start, end);
                                self.terminal_selecting = false;
                                let txt =
                                    TerminalSelection::extract_selected_text(&snap, (start, end));
                                if txt.is_empty() { None } else { Some(txt) }
                            }
                            3 => {
                                let snap = pane.session.snapshot_visible_rows();
                                let start = (row, 0);
                                let end = (row, snap.cols);
                                pane.selection.set_range(start, end);
                                self.terminal_selecting = false;
                                let txt =
                                    TerminalSelection::extract_selected_text(&snap, (start, end));
                                if txt.is_empty() { None } else { Some(txt) }
                            }
                            _ => {
                                pane.selection.start(row, col);
                                self.terminal_selecting = true;
                                None
                            }
                        }
                    } else {
                        self.terminal_selecting = false;
                        None
                    };
                    if let Some(txt) = copied {
                        self.clipboard_set_text(&txt);
                    }
                } else {
                    if let Some(pane) = self.terminal_pane_by_id_mut(layout.pane_id) {
                        pane.selection.clear();
                    }
                    self.terminal_selecting = false;
                }
            } else {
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
                        SidebarMode::Projects => FocusTarget::SidebarProjects,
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
                    SidebarMode::Projects => {
                        self.focus_target = FocusTarget::SidebarProjects;
                        if let Some(pl) = ProjectsPanelLayout::compute_below_y(
                            self.project_store.projects(),
                            &self.projects_panel,
                            &metrics,
                            self.file_tree.root(),
                            content_top_y,
                            true,
                        ) && let Some(hit) = pl.hit_test(x as f32, y as f32)
                        {
                            match hit {
                                ProjectsHitTarget::SaveButton => {
                                    self.prompt_save_current_project();
                                }
                                ProjectsHitTarget::DeleteRow(idx) => {
                                    self.delete_saved_project(idx);
                                }
                                ProjectsHitTarget::ProjectRow(idx) => {
                                    self.projects_panel.select(idx, self.project_store.len());
                                    if let Some(proj) =
                                        self.project_store.projects().get(idx).cloned()
                                    {
                                        self.request_switch_workspace(proj.path);
                                    }
                                }
                            }
                        }
                        return true;
                    }
                }
            }
            return true;
        }

        // 5. Workspace leaf click (Chooser, WorkspaceTerminal, or Code editor).
        if !self.palette.is_open()
            && let Some((leaf_idx, leaf)) = ws_leaves.iter().enumerate().find(|(_, l)| {
                let [px, py, pw, ph] = l.rect_px;
                let xf = x as f32;
                let yf = y as f32;
                xf >= px && xf < px + pw && yf >= py && yf < py + ph
            })
        {
            let pane_id = leaf.pane_id;
            let leaf_rect = leaf.rect_px;
            match self.workspace_panes.get(&pane_id) {
                Some(WorkspacePaneKind::Chooser { .. }) => {
                    self.focus_workspace_pane_id(pane_id);
                    let cl = ChooserLayout::compute(leaf_rect, metrics.scale_factor);
                    if let Some(choice) = cl.hit_test_option(x as f32, y as f32) {
                        self.choose_workspace_pane_kind(choice);
                    }
                    return true;
                }
                Some(WorkspacePaneKind::Terminal(_)) => {
                    self.search_overlay.close();
                    self.focus_workspace_pane_id(pane_id);
                    self.mouse_dragging = false;
                    let grid = self.workspace_terminal_grid_for_pane(leaf_rect);
                    let [bx, by, bw, bh] = grid.body_rect_px;
                    let xf = x as f32;
                    let yf = y as f32;
                    let in_body = xf >= bx && xf < bx + bw && yf >= by && yf < by + bh;
                    if in_body
                        && let Some(WorkspacePaneKind::Terminal(pane)) =
                            self.workspace_panes.get(&pane_id)
                    {
                        let snap = pane.session.snapshot_visible_rows();
                        if let Some(sb) = TerminalScrollbarLayout::compute(
                            grid.body_rect_px,
                            snap.scrollback_len,
                            snap.scrollback_offset,
                            snap.rows as usize,
                            metrics.scale_factor,
                        ) && sb.hit_test_track(xf, yf)
                        {
                            let grab_offset = if sb.hit_test_thumb(xf, yf) {
                                yf - sb.thumb_rect_px[1]
                            } else {
                                let new_offset = sb.scrollback_offset_for_click(yf);
                                pane.session.set_scrollback(new_offset);
                                sb.thumb_rect_px[3] * 0.5
                            };
                            self.terminal_scrollbar_drag = Some(TerminalScrollbarDrag {
                                pane_id,
                                is_workspace: true,
                                thumb_grab_offset_px: grab_offset,
                            });
                            self.terminal_selecting = false;
                            return true;
                        }
                    }
                    if in_body && let Some((row, col)) = grid.pixel_to_cell_clamped(xf, yf) {
                        let now = Instant::now();
                        let copied = if let Some(WorkspacePaneKind::Terminal(pane)) =
                            self.workspace_panes.get_mut(&pane_id)
                        {
                            if let Some(prev_t) = pane.last_click_time
                                && now.duration_since(prev_t) < Duration::from_millis(400)
                                && pane.last_click_cell == Some((row, col))
                            {
                                pane.click_count = (pane.click_count % 3) + 1;
                            } else {
                                pane.click_count = 1;
                            }
                            pane.last_click_time = Some(now);
                            pane.last_click_cell = Some((row, col));
                            pane.press_cell = Some((row, col));
                            pane.drag_moved = false;
                            match pane.click_count {
                                2 => {
                                    let snap = pane.session.snapshot_visible_rows();
                                    let (start, end) = find_word_bounds(&snap, row, col);
                                    pane.selection.set_range(start, end);
                                    self.terminal_selecting = false;
                                    let txt = TerminalSelection::extract_selected_text(
                                        &snap,
                                        (start, end),
                                    );
                                    if txt.is_empty() { None } else { Some(txt) }
                                }
                                3 => {
                                    let snap = pane.session.snapshot_visible_rows();
                                    let start = (row, 0);
                                    let end = (row, snap.cols);
                                    pane.selection.set_range(start, end);
                                    self.terminal_selecting = false;
                                    let txt = TerminalSelection::extract_selected_text(
                                        &snap,
                                        (start, end),
                                    );
                                    if txt.is_empty() { None } else { Some(txt) }
                                }
                                _ => {
                                    pane.selection.start(row, col);
                                    self.terminal_selecting = true;
                                    None
                                }
                            }
                        } else {
                            self.terminal_selecting = false;
                            None
                        };
                        if let Some(txt) = copied {
                            self.clipboard_set_text(&txt);
                        }
                    } else {
                        if let Some(WorkspacePaneKind::Terminal(pane)) =
                            self.workspace_panes.get_mut(&pane_id)
                        {
                            pane.selection.clear();
                        }
                        self.terminal_selecting = false;
                    }
                    return true;
                }
                Some(WorkspacePaneKind::Code(_)) => {
                    let Some(pane_rect) = self.code_pane_rect_for_id(pane_id) else {
                        return false;
                    };
                    let xf = x as f32;
                    let yf = y as f32;
                    let [ex, ey, ew, eh] = pane_rect.editor;
                    if xf >= ex && xf < ex + ew && yf >= ey && yf < ey + eh {
                        let buf_id = match self.workspace_panes.get(&pane_id) {
                            Some(WorkspacePaneKind::Code(c)) => c.active_buffer_id(),
                            _ => return false,
                        };
                        if let Some(doc) = self.buffers.get(buf_id) {
                            let max_scroll = self.editor_view.max_scroll_logical_for_height(
                                self.editor_view.editor_height_logical_for_pane(&pane_rect),
                                doc.len_lines(),
                            );
                            let cur_scroll = if pane_id == self.workspace_focused_pane_id {
                                self.get_active_scroll_y()
                            } else {
                                self.workspace_panes
                                    .get(&pane_id)
                                    .and_then(|k| match k {
                                        WorkspacePaneKind::Code(c) => {
                                            c.view_states.get(&buf_id).map(|vs| vs.scroll_y)
                                        }
                                        _ => None,
                                    })
                                    .unwrap_or(0.0)
                            };
                            if let Some(sb) = EditorScrollbarLayout::compute(
                                pane_rect.editor,
                                cur_scroll,
                                max_scroll,
                                metrics.scale_factor,
                            ) && sb.hit_test_track(xf, yf)
                            {
                                self.focus_workspace_pane_id(pane_id);
                                let grab_offset = if sb.hit_test_thumb(xf, yf) {
                                    yf - sb.thumb_rect_px[1]
                                } else {
                                    let new_scroll = sb.scroll_y_for_click(yf);
                                    self.set_active_scroll_y(new_scroll);
                                    sb.thumb_rect_px[3] * 0.5
                                };
                                self.editor_scrollbar_drag = Some(EditorScrollbarDrag {
                                    pane_id,
                                    thumb_grab_offset_px: grab_offset,
                                });
                                self.editor_scrollbar_hover_pane = Some(pane_id);
                                return true;
                            }
                            let max_scroll_x = max_scroll_x_logical_for_pane(
                                doc,
                                &pane_rect,
                                metrics.scale_factor,
                                self.editor_view.mono_cell_width_logical(),
                                self.editor_view.word_wrap(),
                            );
                            let cur_scroll_x = self
                                .editor_scroll_x_by_pane
                                .get(&pane_id)
                                .copied()
                                .unwrap_or(0.0)
                                .clamp(0.0, max_scroll_x);
                            if let Some(hsb) = EditorHScrollbarLayout::compute(
                                pane_rect.editor,
                                cur_scroll_x,
                                max_scroll_x,
                                metrics.scale_factor,
                            ) && hsb.hit_test_track(xf, yf)
                            {
                                self.focus_workspace_pane_id(pane_id);
                                let grab_offset = if hsb.hit_test_thumb(xf, yf) {
                                    xf - hsb.thumb_rect_px[0]
                                } else {
                                    let new_scroll_x = hsb.scroll_x_for_click(xf);
                                    self.editor_scroll_x_by_pane.insert(pane_id, new_scroll_x);
                                    hsb.thumb_rect_px[2] * 0.5
                                };
                                self.editor_hscrollbar_drag = Some(EditorScrollbarDrag {
                                    pane_id,
                                    thumb_grab_offset_px: grab_offset,
                                });
                                self.editor_hscrollbar_hover_pane = Some(pane_id);
                                return true;
                            }
                        }
                    }
                    let pane_was_active = pane_id == self.workspace_focused_pane_id
                        && self.focus_target == FocusTarget::Editor;
                    let prev_cursor_line = if pane_was_active {
                        Some(self.active_doc().line_col().0)
                    } else {
                        None
                    };
                    self.focus_workspace_pane_id(pane_id);
                    let scroll_y = self.get_active_scroll_y();
                    let scroll_x = self
                        .editor_scroll_x_by_pane
                        .get(&pane_id)
                        .copied()
                        .unwrap_or(0.0);
                    let char_idx = self.editor_view.pixel_to_char_index_in_pane(
                        &pane_rect,
                        scroll_y,
                        self.active_doc(),
                        x + (scroll_x * metrics.scale_factor) as f64,
                        y,
                    );
                    if self.modifiers.alt_key() {
                        self.add_cursor_at_action(char_idx);
                        self.mouse_dragging = false;
                        return true;
                    }
                    let now = Instant::now();
                    let same_target = self.last_click_pane == Some(leaf_idx)
                        && self
                            .last_click_time
                            .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(400))
                        && self.last_click_char == Some(char_idx);
                    let click_count = if same_target {
                        self.last_click_count.saturating_add(1).min(3)
                    } else {
                        1
                    };
                    match click_count {
                        3 => {
                            let doc = self.active_doc_mut();
                            let line = doc.rope().char_to_line(char_idx);
                            let line_start = doc.rope().line_to_char(line);
                            let next_line_start = if line + 1 < doc.len_lines() {
                                doc.rope().line_to_char(line + 1)
                            } else {
                                doc.len_chars()
                            };
                            doc.set_cursor_char(line_start, false);
                            doc.set_cursor_char(next_line_start, true);
                            self.mouse_dragging = false;
                            self.last_click_time = None;
                            self.last_click_char = None;
                            self.last_click_pane = None;
                            self.last_click_count = 0;
                        }
                        2 => {
                            self.active_doc_mut().select_word_at(char_idx);
                            self.mouse_dragging = false;
                            self.last_click_time = Some(now);
                            self.last_click_char = Some(char_idx);
                            self.last_click_pane = Some(leaf_idx);
                            self.last_click_count = 2;
                        }
                        _ => {
                            if pane_was_active && let Some(prev_line) = prev_cursor_line {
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
                            self.last_click_pane = Some(leaf_idx);
                            self.last_click_count = 1;
                        }
                    }
                    return true;
                }
                None => {}
            }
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
        if self.terminal_split_drag.take().is_some() {
            self.last_terminal_divider_pos_px = None;
            self.sync_terminal_pty_size();
            redraw = true;
        }
        if self.split_dragging {
            self.split_dragging = false;
            self.split_drag_path = None;
            self.last_divider_pos_px = None;
            redraw = true;
        }
        if self.terminal_scrollbar_drag.take().is_some() {
            redraw = true;
        }
        if self.editor_scrollbar_drag.take().is_some() {
            redraw = true;
        }
        if self.editor_hscrollbar_drag.take().is_some() {
            redraw = true;
        }
        if self.terminal_selecting {
            // Tern copy-on-select: copy only on a real drag, then clear highlight.
            let copied = if let Some(pane) = self.active_terminal_pane_mut() {
                let moved = pane.drag_moved;
                pane.drag_moved = false;
                pane.press_cell = None;
                let text = if moved {
                    pane.selection
                        .normalized_range()
                        .map(|range| {
                            let snap = pane.session.snapshot_visible_rows();
                            TerminalSelection::extract_selected_text(&snap, range)
                        })
                        .filter(|s| !s.is_empty())
                } else {
                    None
                };
                pane.selection.clear();
                text
            } else {
                None
            };
            if let Some(txt) = copied {
                self.clipboard_set_text(&txt);
            }
            redraw = true;
        }
        self.terminal_selecting = false;
        self.mouse_dragging = false;
        self.cancel_drag_scroll_tick();
        redraw
    }

    fn schedule_drag_scroll_tick(&mut self) {
        if self.drag_scroll_active {
            return;
        }
        if let Some(tx) = &self.ui_debounce_tx {
            let _ = tx.send(UiDebounceMsg::ScheduleDragScroll {
                delay_ms: DRAG_AUTOSCROLL_INTERVAL_MS,
            });
            self.drag_scroll_active = true;
        }
    }

    fn cancel_drag_scroll_tick(&mut self) {
        if !self.drag_scroll_active {
            return;
        }
        self.drag_scroll_active = false;
        if let Some(tx) = &self.ui_debounce_tx {
            let _ = tx.send(UiDebounceMsg::CancelDragScroll);
        }
    }

    fn update_drag_selection_at(&mut self, x: f64, y: f64, step_scroll: bool) -> (bool, bool) {
        let Some(pane_id) = self.active_code_pane_id() else {
            return (false, false);
        };
        let pane_rect = self.active_pane_rect();
        let scale = self.editor_view.scale_factor_f32().max(0.1);
        let line_h = self.editor_view.line_height_logical();
        let cell_w = self.editor_view.mono_cell_width_logical();

        let cur_scroll_y = self.get_active_scroll_y();
        let max_scroll_y = self.editor_view.max_scroll_logical_for_height(
            self.editor_view.editor_height_logical_for_pane(&pane_rect),
            self.active_doc().len_lines(),
        );
        let max_scroll_x = max_scroll_x_logical_for_pane(
            self.active_doc(),
            &pane_rect,
            scale,
            cell_w,
            self.editor_view.word_wrap(),
        );
        let cur_scroll_x = self
            .editor_scroll_x_by_pane
            .get(&pane_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, max_scroll_x);
        let has_hscrollbar =
            EditorHScrollbarLayout::compute(pane_rect.editor, cur_scroll_x, max_scroll_x, scale)
                .is_some();
        let [cl, ct, cr, cb] = editor_text_clip_bounds_px(pane_rect.editor, has_hscrollbar, scale);
        let clip_rect = [
            cl as f32,
            ct as f32,
            (cr - cl).max(0) as f32,
            (cb - ct).max(0) as f32,
        ];

        let (dx, dy) = compute_drag_auto_scroll_delta(clip_rect, x as f32, y as f32, scale, line_h);
        let next_scroll_y = if step_scroll && dy != 0.0 {
            (cur_scroll_y + dy).clamp(0.0, max_scroll_y)
        } else {
            cur_scroll_y
        };
        let next_scroll_x = if step_scroll && dx != 0.0 {
            (cur_scroll_x + dx).clamp(0.0, max_scroll_x)
        } else {
            cur_scroll_x
        };

        let scrolled_y = (next_scroll_y - cur_scroll_y).abs() > 0.01;
        let scrolled_x = (next_scroll_x - cur_scroll_x).abs() > 0.01;
        if scrolled_y {
            self.set_active_scroll_y(next_scroll_y);
        }
        if scrolled_x {
            self.editor_scroll_x_by_pane.insert(pane_id, next_scroll_x);
        }

        let new_char = self.editor_view.pixel_to_char_index_in_pane(
            &pane_rect,
            next_scroll_y,
            self.active_doc(),
            x + (next_scroll_x * scale) as f64,
            y,
        );
        let sel_changed = new_char != self.active_doc().cursor_char();
        if sel_changed {
            self.active_doc_mut().set_cursor_char(new_char, true);
        }

        let can_scroll_y =
            (dy < 0.0 && next_scroll_y > 0.0) || (dy > 0.0 && next_scroll_y < max_scroll_y);
        let can_scroll_x =
            (dx < 0.0 && next_scroll_x > 0.0) || (dx > 0.0 && next_scroll_x < max_scroll_x);
        let needs_tick = (dy != 0.0 && can_scroll_y) || (dx != 0.0 && can_scroll_x);

        (scrolled_y || scrolled_x || sel_changed, needs_tick)
    }

    fn terminal_wheel_lines(&mut self, delta: MouseScrollDelta, scale_factor: f32) -> isize {
        match delta {
            MouseScrollDelta::LineDelta(_, dy) => {
                self.terminal_scroll_pixel_accum = 0.0;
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
                let row_px = (self.config.terminal.line_height * scale_factor).max(1.0);
                self.terminal_scroll_pixel_accum += pos.y as f32;
                let lines = (self.terminal_scroll_pixel_accum / row_px).trunc() as isize;
                if lines != 0 {
                    self.terminal_scroll_pixel_accum -= lines as f32 * row_px;
                }
                lines
            }
        }
    }

    fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        // UX-003: Block wheel scrolling behind modal dialogs.
        if self.confirm_modal.is_some() || self.path_input.is_some() {
            return false;
        }
        if self.palette.is_open() {
            let prev_mode = self.palette.mode();
            let lines = match delta {
                MouseScrollDelta::LineDelta(_, dy) => {
                    if dy > 0.0 {
                        -1isize
                    } else if dy < 0.0 {
                        1isize
                    } else {
                        0
                    }
                }
                MouseScrollDelta::PixelDelta(pos) => {
                    if pos.y > 0.0 {
                        -1isize
                    } else if pos.y < 0.0 {
                        1isize
                    } else {
                        0
                    }
                }
            };
            let action = self.palette.scroll_selection_by(lines);
            return self.apply_palette_action(action, prev_mode);
        }
        if self.hover_tooltip.is_visible()
            && let Some(layout) = self.hover_tooltip_layout_for()
            && let Some((x, y)) = self.cursor_pos_px
            && self.hover_tooltip.contains_px(&layout, x as f32, y as f32)
        {
            let delta_lines = match delta {
                MouseScrollDelta::LineDelta(_, dy) => -dy * 3.0,
                MouseScrollDelta::PixelDelta(pos) => {
                    -(pos.y as f32) / layout.line_height_px.max(1.0)
                }
            };
            let before = self.hover_tooltip.scroll_y;
            self.hover_tooltip
                .scroll_by(delta_lines, layout.max_scroll_lines);
            return self.hover_tooltip.scroll_y != before;
        }
        let mut dismissed = false;
        if self.hover_tooltip.is_visible() {
            self.dismiss_hover_tooltip();
            dismissed = true;
        }
        if self.completion_popup.is_visible()
            && let Some(layout) = self.completion_popup_layout_for()
            && let Some((x, y)) = self.cursor_pos_px
        {
            let [px, py, pw, ph] = layout.panel_rect_px;
            if (x as f32) >= px && (x as f32) < px + pw && (y as f32) >= py && (y as f32) < py + ph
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
                let before = self.completion_popup.window_start();
                self.completion_popup.scroll_by(rows);
                return dismissed || self.completion_popup.window_start() != before;
            }
        }
        if self.code_action_popup.is_visible()
            && let Some(layout) = self.code_action_popup_layout_for()
            && let Some((x, y)) = self.cursor_pos_px
        {
            let [px, py, pw, ph] = layout.panel_rect_px;
            if (x as f32) >= px && (x as f32) < px + pw && (y as f32) >= py && (y as f32) < py + ph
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
                let before = self.code_action_popup.scroll_offset;
                self.code_action_popup.scroll_by(rows);
                return dismissed || self.code_action_popup.scroll_offset != before;
            }
        }
        if self.code_action_popup.is_visible() {
            self.code_action_popup.close();
            dismissed = true;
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
            let mut scrolled = false;
            if lines != 0 {
                match self.sidebar_mode {
                    SidebarMode::Files => {
                        let visible_rows = self.sidebar_visible_rows();
                        let before = self.file_tree.scroll_offset();
                        self.file_tree.scroll_by(lines, visible_rows);
                        scrolled = self.file_tree.scroll_offset() != before;
                    }
                    SidebarMode::Search => {
                        let visible_rows = self.project_search_visible_rows();
                        scrolled = self.project_search.scroll_by(lines, visible_rows);
                    }
                    SidebarMode::Projects => {
                        let visible_rows = self.projects_visible_rows();
                        scrolled = self.projects_panel.scroll_by(
                            lines,
                            self.project_store.len(),
                            visible_rows,
                        );
                    }
                }
            }
            return dismissed || scrolled;
        }

        if let Some((x, y)) = self.cursor_pos_px
            && metrics.contains_terminal(x as f32, y as f32)
        {
            let lines = self.terminal_wheel_lines(delta, metrics.scale_factor);
            if lines != 0 {
                let (layouts, _) = self.terminal_pane_layouts();
                let target_id = layouts
                    .into_iter()
                    .find(|l| {
                        let [px, py, pw, ph] = l.pane_rect_px;
                        (x as f32) >= px
                            && (x as f32) < px + pw
                            && (y as f32) >= py
                            && (y as f32) < py + ph
                    })
                    .map(|l| l.pane_id)
                    .or(self.terminal_focused_pane_id);
                if let Some(id) = target_id
                    && let Some(pane) = self.terminal_pane_by_id(id)
                {
                    pane.session.scroll_by(lines);
                    return true;
                }
            }
            return false;
        }

        if self.completion_popup.is_visible() {
            self.dismiss_completion_popup();
            dismissed = true;
        }
        let (ws_leaves, _) = self.workspace_layout_computed();
        let target_leaf = self
            .cursor_pos_px
            .and_then(|(x, y)| {
                ws_leaves.iter().find(|l| {
                    let [px, py, pw, ph] = l.rect_px;
                    (x as f32) >= px
                        && (x as f32) < px + pw
                        && (y as f32) >= py
                        && (y as f32) < py + ph
                })
            })
            .copied();

        if let Some(leaf) = target_leaf {
            match self.workspace_panes.get(&leaf.pane_id) {
                Some(WorkspacePaneKind::Terminal(_)) => {
                    let session_lines = self.terminal_wheel_lines(delta, metrics.scale_factor);
                    if session_lines != 0
                        && let Some(WorkspacePaneKind::Terminal(pane)) =
                            self.workspace_panes.get(&leaf.pane_id)
                    {
                        pane.session.scroll_by(session_lines);
                        return true;
                    }
                    return dismissed;
                }
                Some(WorkspacePaneKind::Chooser { .. }) => {
                    return dismissed;
                }
                Some(WorkspacePaneKind::Code(_)) => {
                    let pane_rect = self
                        .code_pane_rect_for_id(leaf.pane_id)
                        .unwrap_or_else(|| self.active_pane_rect());
                    let shift = self.modifiers.shift_key();
                    let (dx_logical, dy_raw) = match delta {
                        MouseScrollDelta::LineDelta(dx, dy) => {
                            let step_x = 4.0 * self.editor_view.mono_cell_width_logical();
                            if shift && dx.abs() <= f32::EPSILON {
                                (-dy * step_x, 0.0)
                            } else {
                                (-dx * step_x, dy)
                            }
                        }
                        MouseScrollDelta::PixelDelta(pos) => {
                            let px_x = -(pos.x as f32) / metrics.scale_factor.max(0.1);
                            let px_y = -(pos.y as f32) / metrics.scale_factor.max(0.1);
                            if shift && pos.x.abs() <= f64::EPSILON {
                                (px_y, 0.0)
                            } else {
                                (px_x, pos.y as f32)
                            }
                        }
                    };
                    let mut h_moved = false;
                    if dx_logical.abs() > 1e-4 {
                        let buf_id_opt =
                            self.workspace_panes
                                .get(&leaf.pane_id)
                                .and_then(|k| match k {
                                    WorkspacePaneKind::Code(c) => Some(c.active_buffer_id()),
                                    _ => None,
                                });
                        if let Some(buf_id) = buf_id_opt
                            && let Some(doc) = self.buffers.get(buf_id)
                        {
                            let max_scroll_x = max_scroll_x_logical_for_pane(
                                doc,
                                &pane_rect,
                                metrics.scale_factor,
                                self.editor_view.mono_cell_width_logical(),
                                self.editor_view.word_wrap(),
                            );
                            let cur_x = self
                                .editor_scroll_x_by_pane
                                .get(&leaf.pane_id)
                                .copied()
                                .unwrap_or(0.0)
                                .clamp(0.0, max_scroll_x);
                            let next_x = (cur_x + dx_logical).clamp(0.0, max_scroll_x);
                            if (next_x - cur_x).abs() > 1e-4 {
                                self.editor_scroll_x_by_pane.insert(leaf.pane_id, next_x);
                                h_moved = true;
                            }
                        }
                    }
                    let y_delta = match delta {
                        MouseScrollDelta::LineDelta(_, _) => {
                            MouseScrollDelta::LineDelta(0.0, dy_raw)
                        }
                        MouseScrollDelta::PixelDelta(pos) => {
                            let y_val = if shift && pos.x.abs() <= f64::EPSILON {
                                0.0
                            } else {
                                pos.y
                            };
                            MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(
                                0.0, y_val,
                            ))
                        }
                    };
                    if Some(leaf.pane_id) == self.active_code_pane_id() {
                        let cur_scroll = self.get_active_scroll_y();
                        let total_lines = self.active_doc().len_lines();
                        let next_scroll = match y_delta {
                            MouseScrollDelta::LineDelta(_, y) => {
                                self.editor_view.scroll_wheel_lines_for_pane(
                                    cur_scroll,
                                    y,
                                    &pane_rect,
                                    total_lines,
                                )
                            }
                            MouseScrollDelta::PixelDelta(pos) => {
                                self.editor_view.scroll_wheel_pixels_for_pane(
                                    cur_scroll,
                                    pos.y,
                                    &pane_rect,
                                    total_lines,
                                )
                            }
                        };
                        self.set_active_scroll_y(next_scroll);
                        return dismissed || h_moved || self.get_active_scroll_y() != cur_scroll;
                    } else if let Some(WorkspacePaneKind::Code(pane)) =
                        self.workspace_panes.get_mut(&leaf.pane_id)
                    {
                        let buf_id = pane.active_buffer_id();
                        let total_lines = self.buffers.get(buf_id).map_or(1, Document::len_lines);
                        let entry = pane.view_states.entry(buf_id).or_default();
                        let next_scroll = match y_delta {
                            MouseScrollDelta::LineDelta(_, y) => {
                                self.editor_view.scroll_wheel_lines_for_pane(
                                    entry.scroll_y,
                                    y,
                                    &pane_rect,
                                    total_lines,
                                )
                            }
                            MouseScrollDelta::PixelDelta(pos) => {
                                self.editor_view.scroll_wheel_pixels_for_pane(
                                    entry.scroll_y,
                                    pos.y,
                                    &pane_rect,
                                    total_lines,
                                )
                            }
                        };
                        let moved = entry.scroll_y != next_scroll;
                        entry.scroll_y = next_scroll;
                        return dismissed || h_moved || moved;
                    }
                }
                None => {}
            }
        }
        dismissed
    }

    fn sync_after_editor_change(&mut self, text_mutated: bool) {
        let active_buf = self.active_buffer_id();
        let active_pane_rect = self.active_pane_rect();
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
            self.clamp_all_code_pane_views(active_buf);
            self.clamp_all_pane_scrolls();
            if let Some(doc) = self.buffers.get(active_buf)
                && self.search_overlay.is_open()
            {
                self.search_overlay.refresh(doc);
            }
            self.last_hover_target = None;
            let needs_lsp_sync = self
                .buffers
                .get(active_buf)
                .and_then(Document::path)
                .is_some_and(|p| self.lsp_manager.has_client_for_path(p));
            let needs_git_diff = self.config.git.diff_markers
                && self.git_diffs.get(&active_buf).is_some_and(|s| s.loaded);
            if needs_lsp_sync || needs_git_diff {
                let text = self.buffers.get(active_buf).map(Document::text);
                if needs_lsp_sync
                    && let Some(text) = &text
                    && let Some(doc) = self.buffers.get(active_buf)
                    && let Some(path) = doc.path()
                {
                    self.lsp_manager.route_did_change(path, text);
                }
                if needs_git_diff {
                    self.recompute_git_diff_with_text(active_buf, text.as_deref());
                }
            }
        }
        self.update_window_title();
    }

    fn focused_file_path(&self) -> Option<PathBuf> {
        match self.effective_focus() {
            FocusTarget::SidebarFiles => self
                .file_tree
                .rows()
                .get(self.file_tree.selected_index())
                .map(|row| row.path.clone()),
            FocusTarget::ProjectSearchResults => match self.sidebar_mode {
                SidebarMode::Search => self.project_search.selected_path().map(Path::to_path_buf),
                SidebarMode::Files | SidebarMode::Projects => self
                    .file_tree
                    .rows()
                    .get(self.file_tree.selected_index())
                    .map(|row| row.path.clone()),
            },
            FocusTarget::SidebarProjects => self
                .project_store
                .projects()
                .get(self.projects_panel.selected_index())
                .map(|p| p.path.clone()),
            FocusTarget::Editor | FocusTarget::PaneChooser => self
                .buffers
                .get(self.active_buffer_id())
                .and_then(Document::path)
                .map(Path::to_path_buf),
            FocusTarget::Terminal
            | FocusTarget::WorkspaceTerminal
            | FocusTarget::ProjectSearchInput
            | FocusTarget::Search
            | FocusTarget::Palette => self
                .buffers
                .get(self.active_buffer_id())
                .and_then(Document::path)
                .map(Path::to_path_buf),
        }
    }

    fn copy_focused_file_path(&mut self) {
        let Some(path) = self.focused_file_path() else {
            self.set_status_flash("No file path to copy", Duration::from_secs(2));
            self.request_redraw();
            return;
        };
        let abs = if path.is_absolute() {
            path
        } else {
            std::path::absolute(&path)
                .or_else(|_| std::fs::canonicalize(&path))
                .unwrap_or(path)
        };
        let path_str = abs.to_string_lossy().into_owned();
        self.clipboard_set_text(&path_str);
        self.set_status_flash(format!("Copied path: {path_str}"), Duration::from_secs(3));
        self.request_redraw();
    }

    fn ensure_clipboard(&mut self) {
        if !self.clipboard_init {
            self.clipboard_init = true;
            self.clipboard = arboard::Clipboard::new().ok();
        }
    }

    fn clipboard_set_text(&mut self, text: &str) {
        self.ensure_clipboard();
        if let Some(cb) = &mut self.clipboard {
            let _ = cb.set_text(text.to_string());
        }
    }

    fn clipboard_get_text(&mut self) -> Option<String> {
        self.ensure_clipboard();
        let cb = self.clipboard.as_mut()?;
        cb.get_text().ok()
    }
}

impl ApplicationHandler<LumenEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.renderer.is_some() {
            return;
        }

        #[allow(unused_mut)]
        let mut attrs = Window::default_attributes()
            .with_title(format!("Lumen — {}", self.active_doc().file_name()))
            .with_inner_size(LogicalSize::new(1120.0, 720.0))
            .with_min_inner_size(LogicalSize::new(320.0, 200.0));
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            use winit::platform::x11::WindowAttributesExtX11;
            attrs = WindowAttributesExtWayland::with_name(attrs, "lumen", "lumen");
            attrs = WindowAttributesExtX11::with_name(attrs, "lumen", "lumen");
        }

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                eprintln!("lumen: failed to create window: {err}");
                event_loop.exit();
                return;
            }
        };
        // UX-008: Enable OS IME composition / dead-key commits.
        window.set_ime_allowed(true);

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
                if self.request_quit() {
                    self.save_session_if_enabled();
                    self.shutdown_terminal();
                    for kind in self.workspace_panes.values_mut() {
                        if let WorkspacePaneKind::Terminal(pane) = kind {
                            pane.session.kill();
                        }
                    }
                    self.shutdown_git_worker();
                    self.shutdown_search_worker();
                    self.shutdown_lsp();
                    event_loop.exit();
                } else {
                    self.request_redraw();
                }
            }
            WindowEvent::HoveredFile(path) => {
                self.drag_overlay.push_hovered(path);
                self.request_redraw();
            }
            WindowEvent::HoveredFileCancelled => {
                self.drag_overlay.clear();
                self.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.handle_dropped_paths(vec![path]);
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
                    self.sync_workspace_terminal_pty_sizes();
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
                    self.sync_workspace_terminal_pty_sizes();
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
                self.update_cursor_icon();
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_pos_px = None;
                let had_target = self.last_hover_target.is_some();
                if self.hover_tooltip.is_visible() {
                    self.dismiss_hover_tooltip();
                    self.request_redraw();
                } else if had_target {
                    self.dismiss_hover_tooltip();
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
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                // Tern right-click paste inside terminal pane.
                if !self.palette.is_open()
                    && self.terminal_visible
                    && let Some((x, y)) = self.cursor_pos_px
                {
                    let metrics = self.current_layout_metrics();
                    if metrics.contains_terminal(x as f32, y as f32) {
                        let (layouts, _) = self.terminal_pane_layouts();
                        if let Some(hit) = layouts.into_iter().find(|l| {
                            let [px, py, pw, ph] = l.pane_rect_px;
                            (x as f32) >= px
                                && (x as f32) < px + pw
                                && (y as f32) >= py
                                && (y as f32) < py + ph
                        }) {
                            self.terminal_focused_pane_id = Some(hit.pane_id);
                        }
                        self.focus_target = FocusTarget::Terminal;
                        self.paste_into_focused_terminal();
                        self.request_redraw();
                    }
                }
            }
            WindowEvent::Ime(ime) => {
                if let winit::event::Ime::Commit(text) = ime
                    && !text.is_empty()
                {
                    if let Some(ref mut input) = self.path_input {
                        input.insert_text(&text);
                    } else if self.palette.is_open() {
                        self.palette.handle_text(&text, &mut self.workspace_index);
                    } else if self.rename_popup.is_visible() {
                        self.rename_popup.insert_str(&text);
                    } else if self.search_overlay.is_open() {
                        let active_buf = self.active_buffer_id();
                        if let Some(doc) = self.buffers.get(active_buf) {
                            let action = self.search_overlay.handle_text(&text, doc);
                            if let SearchOverlayAction::JumpTo(m) = action {
                                self.jump_to_match(m);
                            }
                        }
                    } else if self.focus_target == FocusTarget::ProjectSearchInput {
                        if self.project_search.handle_text(&text)
                            == ProjectSearchAction::TriggerSearch
                        {
                            self.trigger_project_search();
                        }
                    } else if self.focus_target == FocusTarget::WorkspaceTerminal {
                        if let Some(pane) = self.focused_workspace_terminal_mut() {
                            let _ = pane.session.write_bytes(text.as_bytes());
                        }
                    } else if self.focus_target == FocusTarget::Terminal {
                        if let Some(pane) = self.focused_terminal_pane_mut() {
                            let _ = pane.session.write_bytes(text.as_bytes());
                        }
                    } else if self.focus_target == FocusTarget::Editor {
                        self.active_doc_mut().insert_str(&text);
                        self.sync_after_editor_change(true);
                    }
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.handle_keyboard(&event) {
                    if self.quit_requested {
                        self.save_session_if_enabled();
                        self.shutdown_terminal();
                        for kind in self.workspace_panes.values_mut() {
                            if let WorkspacePaneKind::Terminal(pane) = kind {
                                pane.session.kill();
                            }
                        }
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
                let metrics = self.current_layout_metrics();
                let active_buf_id = self.active_buffer_id();
                let active_code_pane_id = self.active_code_pane_id();
                let active_scroll = self.get_active_scroll_y();
                let active_file = self.active_doc().path().map(Path::to_path_buf);

                let (ws_leaves, ws_dividers) = self.workspace_layout_computed();
                let tab_bar_override = if !self.workspace_is_split() {
                    Some([0.0, 0.0, metrics.screen_w_px, metrics.tab_bar_h_px])
                } else {
                    None
                };

                let mut pane_rects = Vec::new();
                let mut pane_tabs = Vec::new();
                let mut pane_docs = Vec::new();
                let mut pane_selections: Vec<Vec<Selection>> = Vec::new();
                let mut pane_primaries: Vec<usize> = Vec::new();
                let mut pane_diags = Vec::new();
                let mut pane_markers = Vec::new();
                let mut pane_meta = Vec::new();
                let mut pane_buffer_ids: Vec<u64> = Vec::new();
                let mut pane_numbers: Vec<Option<usize>> = Vec::new();
                let mut choosers: Vec<ChooserRenderInput> = Vec::new();
                let mut ws_term_leaves: Vec<(usize, u64, [f32; 4])> = Vec::new();
                let show_split_number = ws_leaves.len() > 1;

                for (leaf_idx, leaf) in ws_leaves.iter().enumerate() {
                    match self.workspace_panes.get(&leaf.pane_id) {
                        Some(WorkspacePaneKind::Code(pane)) => {
                            let buf_id = pane.active_buffer_id();
                            let doc = self.buffers.get(buf_id).expect("pane buffer exists");
                            let pane_rect = self.editor_view.build_pane_rect(
                                leaf.rect_px,
                                doc.len_lines(),
                                tab_bar_override,
                            );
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
                            let is_active = Some(leaf.pane_id) == active_code_pane_id;
                            let (
                                scroll_y,
                                cursor_char,
                                selection_anchor,
                                selections,
                                primary_index,
                            ) = if is_active {
                                (
                                    active_scroll,
                                    doc.cursor_char(),
                                    doc.selection_anchor(),
                                    doc.selections().to_vec(),
                                    doc.primary_index(),
                                )
                            } else {
                                let len = doc.len_chars();
                                let vs = pane.view_states.get(&buf_id);
                                let (raw_scroll, raw_cursor, raw_anchor, sels, primary) = match vs {
                                    Some(vs) => {
                                        let sels = if !vs.selections.is_empty() {
                                            vs.selections
                                                .iter()
                                                .map(|s| {
                                                    Selection::new(
                                                        s.anchor.min(len),
                                                        s.head.min(len),
                                                    )
                                                })
                                                .collect::<Vec<_>>()
                                        } else {
                                            let head = vs.cursor.min(len);
                                            let anchor = vs
                                                .selection_anchor
                                                .map(|a| a.min(len))
                                                .unwrap_or(head);
                                            vec![Selection::new(anchor, head)]
                                        };
                                        let primary =
                                            vs.primary_index.min(sels.len().saturating_sub(1));
                                        (
                                            vs.scroll_y,
                                            vs.cursor.min(len),
                                            vs.selection_anchor.map(|a| a.min(len)),
                                            sels,
                                            primary,
                                        )
                                    }
                                    None => (0.0, 0, None, vec![Selection::caret(0)], 0),
                                };
                                let clamped_scroll = self.editor_view.clamp_scroll_for_pane(
                                    raw_scroll,
                                    &pane_rect,
                                    doc.len_lines(),
                                );
                                (clamped_scroll, raw_cursor, raw_anchor, sels, primary)
                            };
                            let show_search_highlights =
                                self.search_overlay.is_open() && buf_id == active_buf_id;
                            pane_rects.push(pane_rect);
                            pane_buffer_ids.push(buf_id.0);
                            pane_numbers.push(show_split_number.then_some(leaf_idx + 1));
                            pane_docs.push(doc);
                            pane_tabs.push(tabs);
                            pane_selections.push(selections);
                            pane_primaries.push(primary_index);
                            pane_diags.push(diags);
                            pane_markers.push(markers);
                            let max_scroll_logical =
                                self.editor_view.max_scroll_logical_for_height(
                                    self.editor_view.editor_height_logical_for_pane(&pane_rect),
                                    doc.len_lines(),
                                );
                            let sb_hovered = self.editor_scrollbar_hover_pane == Some(leaf.pane_id);
                            let sb_dragging = self
                                .editor_scrollbar_drag
                                .is_some_and(|d| d.pane_id == leaf.pane_id);
                            let max_scroll_x_logical = max_scroll_x_logical_for_pane(
                                doc,
                                &pane_rect,
                                metrics.scale_factor,
                                self.editor_view.mono_cell_width_logical(),
                                self.editor_view.word_wrap(),
                            );
                            let scroll_x = self
                                .editor_scroll_x_by_pane
                                .get(&leaf.pane_id)
                                .copied()
                                .unwrap_or(0.0)
                                .clamp(0.0, max_scroll_x_logical);
                            let hsb_hovered =
                                self.editor_hscrollbar_hover_pane == Some(leaf.pane_id);
                            let hsb_dragging = self
                                .editor_hscrollbar_drag
                                .is_some_and(|d| d.pane_id == leaf.pane_id);
                            pane_meta.push((
                                scroll_y,
                                cursor_char,
                                selection_anchor,
                                show_search_highlights,
                                is_active,
                                max_scroll_logical,
                                sb_hovered,
                                sb_dragging,
                                scroll_x,
                                max_scroll_x_logical,
                                hsb_hovered,
                                hsb_dragging,
                            ));
                        }
                        Some(WorkspacePaneKind::Chooser {
                            selected_index,
                            hovered_index,
                        }) => {
                            choosers.push(ChooserRenderInput {
                                pane_rect_px: leaf.rect_px,
                                pane_number: show_split_number.then_some(leaf_idx + 1),
                                focused: focus_target == FocusTarget::PaneChooser
                                    && leaf.pane_id == self.workspace_focused_pane_id,
                                selected_index: *selected_index,
                                hovered_index: *hovered_index,
                            });
                        }
                        Some(WorkspacePaneKind::Terminal(_)) => {
                            ws_term_leaves.push((leaf_idx + 1, leaf.pane_id, leaf.rect_px));
                        }
                        None => {}
                    }
                }

                let pane_count = pane_rects.len();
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
                        pane_number: pane_numbers[idx],
                        buffer_id: pane_buffer_ids[idx],
                        max_scroll_logical: pane_meta[idx].5,
                        scrollbar_hovered: pane_meta[idx].6,
                        scrollbar_dragging: pane_meta[idx].7,
                        scroll_x: pane_meta[idx].8,
                        max_scroll_x_logical: pane_meta[idx].9,
                        hscrollbar_hovered: pane_meta[idx].10,
                        hscrollbar_dragging: pane_meta[idx].11,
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
                let (term_layouts, term_dividers) = self.terminal_pane_layouts();
                let Some(renderer) = &mut self.renderer else {
                    return;
                };

                let mut term_render_owned = Vec::new();
                if self.terminal_visible || !ws_term_leaves.is_empty() {
                    let measured_w = renderer.measure_terminal_cell_width_logical(
                        self.config.terminal.font_size,
                        self.config.terminal.line_height,
                    );
                    self.terminal_cell_w_logical = Some(measured_w);
                    self.terminal_wakeup_pending.store(false, Ordering::Release);

                    let header_h_px = (lumen_ui::editor_view::TERMINAL_HEADER_HEIGHT_LOGICAL
                        * metrics.scale_factor)
                        .round();
                    for (pane_num, pane_id, rect_px) in ws_term_leaves {
                        if let Some(WorkspacePaneKind::Terminal(pane)) =
                            self.workspace_panes.get(&pane_id)
                        {
                            let hdr_h = header_h_px.clamp(0.0, rect_px[3].max(0.0));
                            let header_rect_px =
                                [rect_px[0], rect_px[1], rect_px[2].max(0.0), hdr_h];
                            let body_rect_px = [
                                rect_px[0],
                                rect_px[1] + hdr_h,
                                rect_px[2].max(0.0),
                                (rect_px[3] - hdr_h).max(0.0),
                            ];
                            let grid = TerminalGridMetrics::compute(
                                body_rect_px,
                                self.config.terminal.font_size,
                                self.config.terminal.line_height,
                                Some(measured_w),
                                metrics.scale_factor,
                            );
                            if grid.body_rect_px[2] > 0.0 && grid.body_rect_px[3] > 0.0 {
                                let _ = pane.session.resize(grid.rows, grid.cols);
                            }
                            let snapshot = pane.session.snapshot_visible_rows();
                            let shell_label = pane.session.shell_label().to_string();
                            let cwd_label = pane.session.cwd().to_string_lossy().into_owned();
                            let exit_code = pane.exit_code.or_else(|| pane.session.exit_code());
                            let focused = focus_target == FocusTarget::WorkspaceTerminal
                                && self.workspace_focused_pane_id == pane_id;
                            let scrollbar_dragging = self
                                .terminal_scrollbar_drag
                                .is_some_and(|d| d.is_workspace && d.pane_id == pane_id);
                            let scrollbar_hovered = self.cursor_pos_px.is_some_and(|(cx, cy)| {
                                TerminalScrollbarLayout::compute(
                                    grid.body_rect_px,
                                    snapshot.scrollback_len,
                                    snapshot.scrollback_offset,
                                    snapshot.rows as usize,
                                    metrics.scale_factor,
                                )
                                .is_some_and(|sb| sb.hit_test_track(cx as f32, cy as f32))
                            });
                            term_render_owned.push((
                                pane_num,
                                rect_px,
                                header_rect_px,
                                snapshot,
                                grid,
                                pane.selection,
                                shell_label,
                                cwd_label,
                                exit_code,
                                focused,
                                scrollbar_hovered,
                                scrollbar_dragging,
                            ));
                        }
                    }

                    if self.terminal_visible {
                        for (idx, layout) in term_layouts.iter().enumerate() {
                            if let Some(pane) =
                                self.terminal_panes.iter().find(|p| p.id == layout.pane_id)
                            {
                                let grid = TerminalGridMetrics::compute(
                                    layout.body_rect_px,
                                    self.config.terminal.font_size,
                                    self.config.terminal.line_height,
                                    Some(measured_w),
                                    metrics.scale_factor,
                                );
                                if grid.body_rect_px[2] > 0.0 && grid.body_rect_px[3] > 0.0 {
                                    let _ = pane.session.resize(grid.rows, grid.cols);
                                }
                                let snapshot = pane.session.snapshot_visible_rows();
                                let shell_label = pane.session.shell_label().to_string();
                                let cwd_label = pane.session.cwd().to_string_lossy().into_owned();
                                let exit_code = pane.exit_code.or_else(|| pane.session.exit_code());
                                let focused = focus_target == FocusTarget::Terminal
                                    && self.terminal_focused_pane_id == Some(layout.pane_id);
                                let scrollbar_dragging =
                                    self.terminal_scrollbar_drag.is_some_and(|d| {
                                        !d.is_workspace && d.pane_id == layout.pane_id
                                    });
                                let scrollbar_hovered =
                                    self.cursor_pos_px.is_some_and(|(cx, cy)| {
                                        TerminalScrollbarLayout::compute(
                                            grid.body_rect_px,
                                            snapshot.scrollback_len,
                                            snapshot.scrollback_offset,
                                            snapshot.rows as usize,
                                            metrics.scale_factor,
                                        )
                                        .is_some_and(|sb| sb.hit_test_track(cx as f32, cy as f32))
                                    });
                                term_render_owned.push((
                                    idx + 1,
                                    layout.pane_rect_px,
                                    layout.header_rect_px,
                                    snapshot,
                                    grid,
                                    pane.selection,
                                    shell_label,
                                    cwd_label,
                                    exit_code,
                                    focused,
                                    scrollbar_hovered,
                                    scrollbar_dragging,
                                ));
                            }
                        }
                    }
                }

                let term_inputs: Vec<TerminalRenderInput<'_>> = term_render_owned
                    .iter()
                    .map(
                        |(
                            pane_number,
                            pane_rect_px,
                            header_rect_px,
                            snapshot,
                            grid,
                            selection,
                            shell_label,
                            cwd_label,
                            exit_code,
                            focused,
                            scrollbar_hovered,
                            scrollbar_dragging,
                        )| TerminalRenderInput {
                            pane_number: *pane_number,
                            pane_rect_px: *pane_rect_px,
                            header_rect_px: *header_rect_px,
                            snapshot,
                            grid,
                            selection,
                            shell_label: shell_label.as_str(),
                            cwd_label: cwd_label.as_str(),
                            exit_code: *exit_code,
                            font_size: self.config.terminal.font_size,
                            line_height: self.config.terminal.line_height,
                            focused: *focused,
                            resizing: self.terminal_resizing,
                            scrollbar_hovered: *scrollbar_hovered,
                            scrollbar_dragging: *scrollbar_dragging,
                        },
                    )
                    .collect();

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
                    self.project_store.projects(),
                    &self.projects_panel,
                    &self.rename_popup,
                    code_actions_supported,
                    self.split_dragging,
                    focus_target,
                    &active_lsp_status,
                    self.git_branch.as_deref(),
                    diff_counts,
                    &term_inputs,
                    &term_dividers,
                    &pane_rects,
                    &ws_dividers,
                    &choosers,
                    &self.resolved_theme,
                    &self.keymap,
                    status_flash.as_deref(),
                    status_flash_is_error,
                    &self.drag_overlay,
                    self.confirm_modal.as_ref(),
                    self.path_input.as_ref(),
                ) {
                    RenderOutcome::Rendered => {
                        self.recovery_redraws = 0;
                        if self.bench_exit_after_frame && !self.bench_frame_reported {
                            self.bench_frame_reported = true;
                            let ms = self.startup_instant.elapsed().as_secs_f64() * 1000.0;
                            let line = format!("startup_ms={ms:.2}");
                            {
                                use std::io::Write as _;
                                let _ = writeln!(std::io::stdout(), "{line}");
                                let _ = std::io::stdout().flush();
                            }
                            if let Some(ref log_path) = self.bench_log {
                                if let Some(parent) = log_path.parent()
                                    && !parent.as_os_str().is_empty()
                                {
                                    let _ = std::fs::create_dir_all(parent);
                                }
                                let _ = std::fs::write(log_path, format!("{line}\n"));
                            }
                            self.shutdown_terminal();
                            self.shutdown_git_worker();
                            self.shutdown_search_worker();
                            self.shutdown_lsp();
                            event_loop.exit();
                        }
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
                LspEventAction::NoDefinitionFound => {
                    self.set_status_flash("No definition found", Duration::from_secs(3));
                    self.request_redraw();
                }
                LspEventAction::SurfaceError(msg) => {
                    self.set_error_flash(msg, Duration::from_secs(6));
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
                            self.set_error_flash(
                                "Empty resolved code action",
                                Duration::from_secs(4),
                            );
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
            LumenEvent::DragScrollTick => {
                self.drag_scroll_active = false;
                if self.mouse_dragging
                    && !self.palette.is_open()
                    && self.confirm_modal.is_none()
                    && self.path_input.is_none()
                    && let Some((x, y)) = self.cursor_pos_px
                {
                    let (changed, needs_tick) = self.update_drag_selection_at(x, y, true);
                    if needs_tick {
                        self.schedule_drag_scroll_tick();
                    }
                    if changed {
                        self.request_redraw();
                    }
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
                        .workspace_leaf_ids()
                        .get(pane_id)
                        .and_then(|id| self.workspace_panes.get(id))
                        .is_some_and(|kind| matches!(kind, WorkspacePaneKind::Code(pane) if pane.active_buffer_id() == buffer_id))
                {
                    self.request_hover_now(generation, kind, path, buffer_id, pane_id, line, col);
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
                    self.apply_document_symbols_result(generation, buffer_id, symbols, error);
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
                if let Some(pending) = self.pending_resolve_action.take()
                    && generation == self.code_action_resolve_generation.load(Ordering::Acquire)
                {
                    if let Some(err) = error {
                        self.set_error_flash(
                            format!("Resolve failed: {err}"),
                            Duration::from_secs(5),
                        );
                    } else if let Some(action) = action {
                        self.finish_code_action_execution(pending.kind, action);
                    }
                }
            }
            LumenEvent::ExecuteCommandResult {
                generation,
                ok,
                error,
            } => {
                if let Some(pending) = self.pending_execute_command.take()
                    && generation == self.code_action_resolve_generation.load(Ordering::Acquire)
                {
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
                let has_ws_term = self
                    .workspace_panes
                    .values()
                    .any(|k| matches!(k, WorkspacePaneKind::Terminal(_)));
                if self.terminal_visible || has_ws_term {
                    self.request_redraw();
                }
            }
            LumenEvent::TerminalExited { exit_code } => {
                let _ = exit_code;
                let mut changed = false;
                for pane in &mut self.terminal_panes {
                    if let Some(current_exit) = pane.session.exit_code() {
                        pane.exit_code = Some(current_exit);
                        changed = true;
                    }
                }
                let mut has_ws_term = false;
                for kind in self.workspace_panes.values_mut() {
                    if let WorkspacePaneKind::Terminal(pane) = kind {
                        has_ws_term = true;
                        if let Some(current_exit) = pane.session.exit_code() {
                            pane.exit_code = Some(current_exit);
                            changed = true;
                        }
                    }
                }
                if changed && (self.terminal_visible || has_ws_term) {
                    self.request_redraw();
                }
            }
            LumenEvent::GitHeadLoaded {
                buffer_id,
                path,
                generation,
                head_text,
                is_untracked,
            } => {
                if self.apply_git_head_loaded(buffer_id, path, generation, head_text, is_untracked)
                {
                    self.request_redraw();
                }
            }
            LumenEvent::PathPickerResult {
                mode,
                path,
                unavailable,
            } => {
                if let Some(resolved) = path {
                    self.apply_path_input_result(mode, resolved);
                } else if unavailable {
                    self.open_path_inline_fallback(mode);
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

fn pick_folder_dialog(start_dir: &Path) -> Result<Option<PathBuf>, ()> {
    #[cfg(unix)]
    {
        let mut filename_arg = start_dir.to_string_lossy().into_owned();
        if !filename_arg.is_empty() && !filename_arg.ends_with('/') {
            filename_arg.push('/');
        }
        match std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                "--title=Open Folder",
                &format!("--filename={filename_arg}"),
            ])
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                return Ok(None);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
        match std::process::Command::new("kdialog")
            .args([
                "--getexistingdirectory",
                &start_dir.to_string_lossy(),
                "--title",
                "Open Folder",
            ])
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let escaped = start_dir.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = 'Open Folder'; \
             $d.SelectedPath = '{escaped}'; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $d.SelectedPath }}"
        );
        match std::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = start_dir;
        Err(())
    }
}

fn pick_open_file_dialog(start_path: &Path, title: &str) -> Result<Option<PathBuf>, ()> {
    #[cfg(unix)]
    {
        let filename_arg = start_path.to_string_lossy().into_owned();
        match std::process::Command::new("zenity")
            .args([
                "--file-selection",
                &format!("--title={title}"),
                &format!("--filename={filename_arg}"),
            ])
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                return Ok(None);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
        match std::process::Command::new("kdialog")
            .args([
                "--getopenfilename",
                &start_path.to_string_lossy(),
                "--title",
                title,
            ])
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let escaped_title = title.replace('\'', "''");
        let escaped_dir = start_path
            .parent()
            .unwrap_or(start_path)
            .to_string_lossy()
            .replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{escaped_title}'; \
             $d.InitialDirectory = '{escaped_dir}'; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $d.FileName }}"
        );
        match std::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (start_path, title);
        Err(())
    }
}

fn pick_save_file_dialog(
    start_path: &Path,
    title: &str,
    confirm_overwrite: bool,
) -> Result<Option<PathBuf>, ()> {
    #[cfg(unix)]
    {
        let filename_arg = start_path.to_string_lossy().into_owned();
        let title_arg = format!("--title={title}");
        let file_arg = format!("--filename={filename_arg}");
        let mut args = vec!["--file-selection", "--save", &title_arg, &file_arg];
        if confirm_overwrite {
            args.push("--confirm-overwrite");
        }
        match std::process::Command::new("zenity").args(&args).output() {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                return Ok(None);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
        match std::process::Command::new("kdialog")
            .args([
                "--getsavefilename",
                &start_path.to_string_lossy(),
                "--title",
                title,
            ])
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let escaped_title = title.replace('\'', "''");
        let escaped_dir = start_path
            .parent()
            .unwrap_or(start_path)
            .to_string_lossy()
            .replace('\'', "''");
        let escaped_name = start_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .replace('\'', "''");
        let overwrite = if confirm_overwrite { "$true" } else { "$false" };
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.SaveFileDialog; \
             $d.Title = '{escaped_title}'; \
             $d.InitialDirectory = '{escaped_dir}'; \
             $d.FileName = '{escaped_name}'; \
             $d.OverwritePrompt = {overwrite}; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ Write-Output $d.FileName }}"
        );
        match std::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            Ok(out) => {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Ok(Some(PathBuf::from(s)));
                    }
                }
                Ok(None)
            }
            Err(_) => Err(()),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (start_path, title, confirm_overwrite);
        Err(())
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
        let workspace_tree = WorkspaceSplitNode::Leaf(1);
        let mut workspace_panes = HashMap::new();
        workspace_panes.insert(1, WorkspacePaneKind::Code(PaneState::new(1, initial_id)));
        let git_branch = detect_branch_for_doc_or_root(
            buffers.get(initial_id).and_then(Document::path),
            &workspace_root,
        );
        let file_tree = FileTree::new(&workspace_root);
        let resolved_theme = ResolvedTheme::from_config(&config.theme);
        let (keymap, keymap_warnings) = match config_path_override.as_ref() {
            Some(cp) => {
                let kp = lumen_core::resolve_keybindings_path_for_config(cp);
                lumen_core::load_keybindings_from_path(&kp)
            }
            None => (lumen_core::Keymap::default_keymap(), Vec::new()),
        };
        let project_search =
            ProjectSearchPanelState::new(config.search.case_sensitive, config.search.use_regex);
        let lsp_manager = LspManager::with_config(config.lsp.clone());
        let mut app = Self {
            buffers,
            workspace_tree,
            workspace_panes,
            workspace_focused_pane_id: 1,
            workspace_next_pane_id: 2,
            last_active_code_pane_id: Some(1),
            split_drag_path: None,
            active_scroll_y: 0.0,
            last_synced_editor_scroll: 0.0,
            editor_view: EditorView::default(),
            highlighter: SyntaxHighlighter::new(),
            workspace_index: WorkspaceIndex::new(workspace_root),
            file_tree,
            sidebar_mode: SidebarMode::Files,
            project_search,
            project_store: ProjectStore::new(),
            projects_panel: ProjectsPanelState::new(),
            search_tx: None,
            search_generation: Arc::new(AtomicU64::new(0)),
            palette: PaletteState::new(),
            search_overlay: SearchOverlayState::new(),
            drag_overlay: DragOverlayState::new(),
            confirm_modal: None,
            path_input: None,
            focus_target: FocusTarget::Editor,
            global_config: config.clone(),
            config,
            config_load_had_error,
            trust_store: TrustStore::new(),
            workspace_trusted: false,
            has_workspace_config: false,
            restricted_workspace_keys: Vec::new(),
            resolved_theme,
            theme_preview_backup: None,
            keymap,
            keymap_warnings,
            status_flash: None,
            sidebar_resizing: false,
            split_dragging: false,
            last_divider_pos_px: None,
            quit_requested: false,
            config_path_override,
            trust_store_path_override: None,
            git_branch,
            cursor_pos_px: None,
            mouse_dragging: false,
            drag_scroll_active: false,
            last_click_time: None,
            last_click_char: None,
            last_click_pane: None,
            last_click_count: 0,
            last_cursor_icon: winit::window::CursorIcon::Default,
            clipboard: None,
            lsp_manager,
            lsp_ui: LspUiState::new(),
            completion_popup: CompletionPopupState::new(),
            hover_tooltip: HoverTooltipState::new(),
            rename_popup: RenamePopupState::new(),
            code_action_popup: CodeActionPopupState::new(),
            completion_generation: Arc::new(AtomicU64::new(0)),
            hover_generation: Arc::new(AtomicU64::new(0)),
            last_hover_target: None,
            last_window_title: std::cell::RefCell::new(String::new()),
            clipboard_init: false,
            rename_generation: Arc::new(AtomicU64::new(0)),
            symbols_generation: Arc::new(AtomicU64::new(0)),
            code_actions_generation: Arc::new(AtomicU64::new(0)),
            code_action_resolve_generation: Arc::new(AtomicU64::new(0)),
            formatting_generation: Arc::new(AtomicU64::new(0)),
            ui_debounce_tx: None,
            active_completion_request: None,
            active_hover_request: None,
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
            terminal_panes: Vec::new(),
            terminal_split_tree: None,
            terminal_focused_pane_id: None,
            terminal_next_pane_id: 1,
            terminal_pane_fullscreen: false,
            window_fullscreen: false,
            terminal_visible: false,
            terminal_resizing: false,
            terminal_split_drag: None,
            last_terminal_divider_pos_px: None,
            terminal_selecting: false,
            terminal_scrollbar_drag: None,
            editor_scrollbar_drag: None,
            editor_scrollbar_hover_pane: None,
            editor_hscrollbar_drag: None,
            editor_hscrollbar_hover_pane: None,
            editor_scroll_x_by_pane: HashMap::new(),
            terminal_scroll_pixel_accum: 0.0,
            terminal_wakeup_pending: Arc::new(AtomicBool::new(false)),
            terminal_cell_w_logical: None,
            git_diffs: HashMap::new(),
            next_git_generation: 0,
            git_latest_gen: Arc::new(Mutex::new(HashMap::new())),
            git_tx: None,
            modifiers: ModifiersState::empty(),
            renderer: None,
            recovery_redraws: 0,
            bench_exit_after_frame: false,
            bench_log: None,
            startup_instant: Instant::now(),
            bench_frame_reported: false,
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
                | Ok(LumenEvent::DragScrollTick)
                | Ok(LumenEvent::PrepareRenameResult { .. })
                | Ok(LumenEvent::RenameResult { .. })
                | Ok(LumenEvent::DocumentSymbolsResult { .. })
                | Ok(LumenEvent::CodeActionsResult { .. })
                | Ok(LumenEvent::CodeActionResolved { .. })
                | Ok(LumenEvent::ExecuteCommandResult { .. })
                | Ok(LumenEvent::FormatResult { .. })
                | Ok(LumenEvent::TerminalOutput)
                | Ok(LumenEvent::TerminalExited { .. })
                | Ok(LumenEvent::GitHeadLoaded { .. })
                | Ok(LumenEvent::PathPickerResult { .. }) => {}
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
    #[test]
    fn hover_key_unchanged_detects_same_target() {
        let k = (BufferId(1), 0, 3, 4);
        assert!(hover_key_unchanged(Some(k), k));
        assert!(!hover_key_unchanged(None, k));
        assert!(!hover_key_unchanged(Some(k), (BufferId(1), 0, 3, 5)));
    }

    #[test]
    fn noop_cursor_move_reports_no_selection_change() {
        let mut doc = Document::new();
        assert!(!selection_changed_by(&mut doc, |d| d.move_left_with_selection(false)));
        doc.insert_str("ab");
        assert!(selection_changed_by(&mut doc, |d| d.move_left_with_selection(false)));
        assert!(selection_changed_by(&mut doc, |d| d.move_home_with_selection(false)));
        assert!(!selection_changed_by(&mut doc, |d| d.move_home_with_selection(false)));
    }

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

        let long_a: String = (0..120).map(|i| format!("line {i} alpha\n")).collect();
        let long_b: String = (0..120).map(|i| format!("row {i} beta\n")).collect();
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
        assert_eq!(app.test_active_pane().active_tab, 1);
        assert_eq!(app.editor_view.scroll_y_logical(), 0.0);

        // Scroll tab 1, then re-open path_a: should deduplicate and restore tab 0's scroll.
        app.editor_view
            .set_scroll_y_logical(140.0, app.active_doc().len_lines());
        assert!(app.open_document_path(&path_a, true));
        assert_eq!(app.buffers.len(), 2);
        assert_eq!(app.test_active_pane().active_tab, 0);
        assert_eq!(app.editor_view.scroll_y_logical(), 300.0);

        // Clicking on tab 1 in the tab bar should switch back to tab 1 and restore 140.0.
        let pane = app.test_active_pane();
        let tabs = app.buffers.tab_infos_for(&pane.tabs, pane.active_tab);
        let layout = TabBarLayout::compute(&tabs, 1280.0, 1.0);
        let tab1_rect = layout.items[1].rect_px;
        assert!(app.handle_tab_bar_click(
            (tab1_rect[0] + tab1_rect[2] * 0.5) as f64,
            (tab1_rect[1] + tab1_rect[3] * 0.5) as f64
        ));
        assert_eq!(app.test_active_pane().active_tab, 1);
        assert_eq!(app.editor_view.scroll_y_logical(), 140.0);

        // Search overlay open, type, jump, and center_on_line on tab 1.
        app.active_doc_mut().set_cursor_line_col(50, 0);
        let active_id = app.active_buffer_id();
        app.search_overlay.open(app.buffers.get(active_id).unwrap());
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
        let tab_b_id = app.active_buffer_id();
        app.test_active_pane_mut().view_states.insert(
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
        assert!(!app.test_active_pane().view_states.contains_key(&tab_b_id));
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
        let active_id = app.active_buffer_id();

        app.editor_view
            .set_scroll_y_logical(260.0, app.active_doc().len_lines());
        assert_eq!(app.editor_view.scroll_y_logical(), 260.0);

        // Re-opening the already-active path must not reset or overwrite its scroll offset.
        assert!(app.open_document_path(&file_a, true));
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(app.active_buffer_id(), active_id);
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
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("b"),
            None
        ));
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
        let active_id = app.active_buffer_id();
        app.search_overlay.open(app.buffers.get(active_id).unwrap());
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
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("b"),
            None
        ));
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
        assert!(!send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("x"),
            Some("x")
        ));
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
        assert!(!send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("a"),
            None
        ));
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

        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("-"),
            None
        ));
        assert_eq!(app.editor_view.font_size_logical(), 18.0);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("="),
            None
        ));
        assert_eq!(app.editor_view.font_size_logical(), 19.0);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("0"),
            None
        ));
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
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("s"),
            None
        ));
        assert!(!app.config_load_had_error);
        assert_eq!(app.editor_view.font_size_logical(), 22.0);
        assert_eq!(app.editor_view.line_height_logical(), 32.0);
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.editor_view.sidebar_width_logical(), 280.0);
        assert_eq!(
            app.resolved_theme.accent.to_srgb_bytes(),
            [0x12, 0x34, 0x56]
        );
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
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("s"),
            None
        ));
        assert!(app.config_load_had_error);
        assert_eq!(app.editor_view.font_size_logical(), 18.0);
        assert_eq!(
            app.resolved_theme.accent.to_srgb_bytes(),
            [0xF5, 0x9E, 0x0B]
        );
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), broken_content);
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("Invalid config.toml"))
        );

        // Ctrl+Q with dirty buffer opens the unsaved-changes confirm modal instead of silently quitting.
        assert!(!app.quit_requested);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("q"),
            None
        ));
        assert!(!app.quit_requested);
        assert!(app.confirm_modal.is_some());
        // Pressing D discards and proceeds with quit.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("d"),
            None
        ));
        assert!(app.quit_requested);
        assert!(app.confirm_modal.is_none());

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

        let cfg = LumenConfig {
            search: SearchConfig {
                max_results: 500,
                case_sensitive: false,
                use_regex: false,
            },
            ..Default::default()
        };
        let mut app = App::new_with_config(Document::new(), base.clone(), cfg, None);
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
        assert!(app.workspace_is_split());
        assert_eq!(app.test_active_pane_index(), 1);
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        // Press '1' to select Code (opens empty untitled file), then open file_a to test shared edits.
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("1"),
            Some("1")
        ));
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert!(app.open_document_path(&file_a, true));
        assert_eq!(app.buffers.len(), 1);

        // Ctrl+Shift+\ (even when logical key is `|` on US keyboards) creates a recursive horizontal split with Chooser,
        // and Esc closes the Chooser split back to 2 panes.
        assert!(send_key_with_physical(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("|"),
            Some(PhysicalKey::Code(KeyCode::Backslash)),
            None
        ));
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None
        ));
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // ViewSwitchSplitOrientation switches the 2-pane split to horizontal.
        app.execute_command(CommandId::ViewSwitchSplitOrientation);
        match &app.workspace_tree {
            WorkspaceSplitNode::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Horizontal),
            _ => panic!("expected horizontal split"),
        }

        // Switch back to vertical split and drag divider within 0.2..=0.8.
        app.execute_command(CommandId::ViewSwitchSplitOrientation);
        let m = app.current_layout_metrics();
        let div = m.split_divider.expect("vertical divider");
        app.handle_cursor_moved(div.line_rect_px[0] as f64, 200.0);
        assert!(app.handle_left_mouse_press());
        assert!(app.split_dragging);
        // Same integer pixel does not trigger redundant redraw.
        assert!(!app.handle_cursor_moved(div.line_rect_px[0] as f64 + 0.1, 200.0));
        // Far left clamps to 0.2, dragging right updates ratio.
        assert!(app.handle_cursor_moved(50.0, 200.0));
        match &app.workspace_tree {
            WorkspaceSplitNode::Split { ratio, .. } => {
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
        assert_eq!(app.test_active_pane_index(), 1);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        let p0_scroll = app
            .test_pane(0)
            .unwrap()
            .view_states
            .get(&app.active_buffer_id())
            .unwrap()
            .scroll_y;
        assert!(p0_scroll > 0.0);
        assert_eq!(app.get_active_scroll_y(), 0.0);

        // Scroll pane 0 down to line 115 and place cursor near EOF; then delete lines in pane 1.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("1"),
            None
        ));
        assert_eq!(app.test_active_pane_index(), 0);
        let shared_id = app.active_buffer_id();
        app.active_doc_mut().set_cursor_line_col(115, 0);
        let pane0_max = app
            .editor_view
            .center_on_line_in_pane(&m_after.panes[0], 115, 120);
        app.set_active_scroll_y(pane0_max);

        // Ctrl+2 switches to pane 1; verify pane 0 state saved, then truncate document in pane 1.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("2"),
            None
        ));
        assert_eq!(app.test_active_pane_index(), 1);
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
            .test_pane(0)
            .unwrap()
            .view_states
            .get(&shared_id)
            .unwrap();
        assert!(sibling_vs.cursor <= 2);
        assert_eq!(sibling_vs.scroll_y, 0.0);

        // Undo in pane 1 restores full text live for both panes.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("z"),
            None
        ));
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("z"),
            None
        ));
        assert_eq!(app.active_doc().text(), text_a);
        assert!(!app.active_doc().is_dirty());

        // Open a second dirty untitled buffer in pane 1, then close pane 1 with Ctrl+Alt+W:
        // dirty untitled buffer must be preserved in surviving pane 0!
        app.execute_command(CommandId::FileNewTab);
        let dirty_id = app.active_buffer_id();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("u"),
            Some("unsaved")
        ));
        assert!(app.active_doc().is_dirty());

        // Also open clean file_b in pane 1 so we verify clean unreferenced buffers are dropped.
        assert!(app.open_document_path(&file_b, true));
        let clean_b_id = app.active_buffer_id();

        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::ALT,
            key_char("w"),
            None
        ));
        assert!(!app.workspace_is_split());
        assert!(app.buffers.contains(dirty_id));
        assert!(app.test_active_pane().tabs.contains(&dirty_id));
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
        assert!(app.workspace_is_split());
        assert_eq!(app.test_active_pane_index(), 1);
        assert!(app.open_document_path(&file_b, true));

        app.execute_command(CommandId::EditFindInFile);
        if let SearchOverlayAction::JumpTo(hit) = app.search_overlay.handle_text(
            "alpha_match",
            app.buffers.get(app.active_buffer_id()).unwrap(),
        ) {
            app.jump_to_match(hit);
        }
        assert_eq!(app.search_overlay.matches().len(), 0);

        app.execute_command(CommandId::ViewFocusOtherPane);
        assert_eq!(app.test_active_pane_index(), 0);
        assert_eq!(app.search_overlay.matches().len(), 3);

        app.execute_command(CommandId::ViewSwitchSplitOrientation);
        match &app.workspace_tree {
            WorkspaceSplitNode::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Horizontal),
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
        assert_eq!(app.test_active_pane_index(), 1);

        app.execute_command(CommandId::ViewCloseSplitPane);
        assert!(!app.workspace_is_split());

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

        // Split horizontally, choose Code, and open the 20-line file in active pane 1, then scroll down.
        app.execute_command(CommandId::ViewSplitDown);
        assert!(app.workspace_is_split());
        assert!(app.choose_workspace_pane_kind(0));
        assert!(app.open_document_path(&file, true));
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
        let mut app =
            App::new_with_config(Document::open_file(&file).unwrap(), base.clone(), cfg, None);
        app.editor_view.resize(1280, 720, 1.0, 1);

        assert!(app.terminal_panes.is_empty());
        assert!(!app.terminal_visible);
        assert_eq!(app.focus_target, FocusTarget::Editor);

        // TerminalClear when unspawned must be a strict no-op (no lazy spawn).
        app.execute_command(CommandId::TerminalClear);
        assert!(app.terminal_panes.is_empty());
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
        assert!(!app.terminal_panes.is_empty());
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
        assert!(!app.terminal_panes.is_empty());
        assert_eq!(app.focus_target, FocusTarget::Editor);

        app.shutdown_terminal();
        assert!(app.terminal_panes.is_empty());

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
        assert!(bad_app.terminal_panes.is_empty());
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
        if let Some(pane) = app.focused_terminal_pane_mut() {
            pane.selection.clear();
        }
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            key_char("c"),
            None
        ));

        // Editor global shortcuts do NOT trigger while Terminal is focused.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("b"),
            None
        ));
        assert!(!app.editor_view.sidebar_visible());
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("f"),
            None
        ));
        assert!(!app.search_overlay.is_open());
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("p"),
            None
        ));
        assert!(!app.palette.is_open());
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("s"),
            None
        ));
        assert!(app.active_status_flash().is_none());
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("w"),
            None
        ));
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
        assert!(app.terminal_panes.is_empty());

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
            &app.buffers.tab_infos_for(
                &app.test_active_pane().tabs,
                app.test_active_pane().active_tab,
            ),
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
        let buf_a = app.active_buffer_id();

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
        assert_eq!(app.git_diffs.get(&buf_a).unwrap().markers.added_count, 1);

        // Split pane: choose Code and open file_a so both panes reference the same buf_a.
        app.execute_command(CommandId::ViewSplitRight);
        assert!(app.choose_workspace_pane_kind(0));
        assert!(app.open_document_path(&file_a, true));
        assert_eq!(app.test_pane(0).unwrap().active_buffer_id(), buf_a);
        assert_eq!(app.test_pane(1).unwrap().active_buffer_id(), buf_a);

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
        let base = std::env::temp_dir().join(format!("lumen_app_session_{}", std::process::id()));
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

        assert!(app.workspace_is_split());
        assert_eq!(app.test_active_pane_index(), 1);
        assert!(matches!(
            &app.workspace_tree,
            WorkspaceSplitNode::Split { axis: SplitAxis::Vertical, ratio, .. }
                if (ratio - 0.35).abs() < 1e-4
        ));
        assert!(app.editor_view.sidebar_visible());
        assert_eq!(app.editor_view.sidebar_width_logical(), 300.0);
        assert_eq!(app.active_doc().line_col(), (4, 1));
        assert!(app.get_active_scroll_y() > 0.0);
        let pane0 = app.test_pane(0).unwrap();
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

        // Missing-only session falls back to the pane chooser instead of an untitled file.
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
        assert!(!app.workspace_is_split());
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        assert!(matches!(
            app.workspace_panes.get(&app.workspace_focused_pane_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ));

        // Opening a fresh project with no saved session also shows the chooser.
        let fresh_dir = base.join("fresh_project");
        std::fs::create_dir_all(&fresh_dir).unwrap();
        let fresh_file = fresh_dir.join("main.rs");
        std::fs::write(&fresh_file, "fn main() {}\n").unwrap();
        app.session_disabled = true;
        app.switch_workspace_now(fresh_dir.clone());
        assert!(!app.workspace_is_split());
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        assert!(matches!(
            app.workspace_panes.get(&app.workspace_focused_pane_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ));

        // Opening a file while the chooser is shown switches the pane to Code and opens it.
        assert!(app.open_document_path(&fresh_file, true));
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert!(matches!(
            app.workspace_panes.get(&app.workspace_focused_pane_id),
            Some(WorkspacePaneKind::Code(_))
        ));
        assert_eq!(app.active_doc().file_name(), "main.rs");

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
        let buf_id = app.active_buffer_id();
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
        app.completion_popup
            .open(1, buf_id, 0, (1, 8), vec![candidate], false, "fo");
        let item = app.completion_popup.selected_item().cloned().unwrap();
        app.accept_completion_item(item);
        assert_eq!(
            app.active_doc().text(),
            "// Ελληνικά 🦀\nlet x = foo(arg);\n"
        );
        assert_eq!(app.active_doc().line_col(), (1, 15));
        assert!(!app.completion_popup.is_visible());
        assert!(app.active_doc_mut().undo());
        assert_eq!(app.active_doc().text(), initial);
        assert!(app.active_doc_mut().redo());
        assert_eq!(
            app.active_doc().text(),
            "// Ελληνικά 🦀\nlet x = foo(arg);\n"
        );

        // Fallback without textEditRange replaces the word prefix including PHP `$`.
        let mut php_app = App::new_for_test(
            Document::from_text_with_language("$va", Language::Php),
            base.clone(),
        );
        php_app.editor_view.resize(1280, 720, 1.0, 1);
        php_app.active_doc_mut().set_cursor_line_col(0, 3);
        let php_buf = php_app.active_buffer_id();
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
        php_app
            .completion_popup
            .open(2, php_buf, 0, (0, 3), vec![php_candidate], false, "va");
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

        let mut app = App::new_for_test(Document::open_file(&file_a).unwrap(), base.clone());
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
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("Skipped 1 missing"))
        );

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
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("g"),
            None
        ));
        assert!(app.palette.is_open());
        assert_eq!(app.palette.mode(), PaletteMode::GoToLine);
        for ch in ["4", "2", ":", "3"] {
            let _ = send_key(&mut app, ModifiersState::empty(), key_char(ch), Some(ch));
        }
        assert_eq!(app.active_doc().line_col(), (41, 2));
        // Esc cancels and restores origin.
        let _ = send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None,
        );
        assert!(!app.palette.is_open());
        assert_eq!(app.active_doc().line_col(), (0, 0));

        // Ctrl+P + ':' prefix switches palette mode and Enter commits with history.
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("p"),
            None
        ));
        assert_eq!(app.palette.mode(), PaletteMode::Files);
        let _ = send_key(&mut app, ModifiersState::empty(), key_char(":"), Some(":"));
        assert_eq!(app.palette.mode(), PaletteMode::GoToLine);
        for ch in ["4", "2"] {
            let _ = send_key(&mut app, ModifiersState::empty(), key_char(ch), Some(ch));
        }
        assert_eq!(app.active_doc().line_col(), (41, 0));
        let _ = send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Enter),
            None,
        );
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
        assert_eq!(app.active_doc().text(), "// Ελληνικά 🦀\nlet bar = bar;\n");
        assert!(app.active_doc().is_dirty());
        assert_eq!(
            std::fs::read_to_string(&closed_file).unwrap(),
            "line1\r\nlet bar = bar;\r\n"
        );
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("Renamed to 'bar'"))
        );
        // Single undo reverts all open-buffer edits.
        assert!(app.active_doc_mut().undo());
        assert_eq!(app.active_doc().text(), open_initial);

        // Unsupported resource ops abort with zero mutations.
        let before_open = app.active_doc().text();
        app.apply_rename_result(
            5,
            "baz".to_string(),
            vec![(
                open_file.clone(),
                vec![Utf16TextEdit::new(1, 4, 1, 7, "baz")],
            )],
            vec!["create file:///tmp/new.rs".to_string()],
            None,
        );
        assert_eq!(app.active_doc().text(), before_open);
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("unsupported"))
        );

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

        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("d"),
            None
        ));
        assert_eq!(app.active_doc().selected_text().as_deref(), Some("foo"));
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("d"),
            None
        ));
        assert_eq!(app.active_doc().selections().len(), 2);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("d"),
            None
        ));
        assert_eq!(app.active_doc().selections().len(), 3);

        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("X"),
            Some("X")
        ));
        assert_eq!(app.active_doc().text(), "X X X");
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("z"),
            None
        ));
        assert_eq!(app.active_doc().text(), "foo foo foo");
        assert_eq!(app.active_doc().selections().len(), 3);
        let _ = send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None,
        );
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
        let buf_id = app.active_buffer_id();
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
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("format skipped"))
        );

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
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("format timed out"))
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn theme_picker_preview_revert_and_commit_persists_config() {
        let base =
            std::env::temp_dir().join(format!("lumen_m14_theme_picker_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let cfg_path = base.join("config.toml");

        let mut app = App::new_with_config_and_path(
            Document::from_text("hello\n"),
            base.clone(),
            LumenConfig::default(),
            None,
            cfg_path.clone(),
        );
        let original_preset = app.resolved_theme.preset_id;
        assert_eq!(original_preset, "lumen-amber");

        app.execute_command(CommandId::ThemeSelectColorTheme);
        assert!(app.palette.is_open());
        assert_eq!(app.palette.mode(), PaletteMode::Themes);

        // Preview next theme with ArrowDown
        app.handle_key_input(
            ElementState::Pressed,
            &Key::Named(NamedKey::ArrowDown),
            None,
        );
        assert_eq!(app.resolved_theme.preset_id, "lumen-slate");

        // Escape reverts preview
        app.handle_key_input(ElementState::Pressed, &Key::Named(NamedKey::Escape), None);
        assert!(!app.palette.is_open());
        assert_eq!(app.resolved_theme.preset_id, "lumen-amber");

        // Re-open, move down, commit with Enter -> saves config.toml
        app.execute_command(CommandId::ThemeSelectColorTheme);
        app.handle_key_input(
            ElementState::Pressed,
            &Key::Named(NamedKey::ArrowDown),
            None,
        );
        app.handle_key_input(ElementState::Pressed, &Key::Named(NamedKey::Enter), None);
        assert!(!app.palette.is_open());
        assert_eq!(app.resolved_theme.preset_id, "lumen-slate");
        assert_eq!(app.config.theme.preset, "lumen-slate");
        let (reloaded, warn) = lumen_core::load_config_from_path(&cfg_path);
        assert!(warn.is_none());
        assert_eq!(reloaded.theme.preset, "lumen-slate");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn keymap_dispatch_and_ctrl_d_scoping() {
        let base =
            std::env::temp_dir().join(format!("lumen_m14_keymap_scope_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let app = App::new_with_config(
            Document::from_text("foo foo\n"),
            base.clone(),
            LumenConfig::default(),
            None,
        );
        let ctrl_d = lumen_core::KeyChord::parse("Ctrl+D").unwrap();
        assert_eq!(
            app.keymap.lookup(ctrl_d, lumen_core::KeyContext::Editor),
            Some(CommandId::EditSelectNextOccurrence)
        );
        assert_eq!(
            app.keymap.lookup(ctrl_d, lumen_core::KeyContext::Terminal),
            None
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn keybindings_live_reload_on_save_surfaces_warnings() {
        let base = std::env::temp_dir().join(format!("lumen_m14_kb_reload_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let cfg_path = base.join("config.toml");
        let kb_path = lumen_core::resolve_keybindings_path_for_config(&cfg_path);

        let mut app = App::new_with_config_and_path(
            Document::from_text("hello\n"),
            base.clone(),
            LumenConfig::default(),
            None,
            cfg_path.clone(),
        );

        app.execute_command(CommandId::ConfigOpenKeybindings);
        assert!(kb_path.exists());
        assert_eq!(
            app.active_doc().path().map(normalize_path),
            Some(normalize_path(&kb_path))
        );

        // Overwrite with an invalid binding command to surface warning on reload
        let bad_toml = r#"
[[bindings]]
key = "Ctrl+Alt+Z"
command = "does.not.exist"
"#;
        let len = app.active_doc().len_chars();
        app.active_doc_mut().select_all();
        app.active_doc_mut().insert_str(bad_toml);
        let _ = len;
        app.execute_command(CommandId::FileSave);
        assert!(!app.keymap_warnings.is_empty());

        app.execute_command(CommandId::ConfigShowKeybindingWarnings);
        assert!(
            app.active_status_flash()
                .is_some_and(|m| m.contains("Keybindings"))
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn terminal_ctrl_shift_r_from_editor_and_session_roundtrip() {
        let base = std::env::temp_dir().join(format!(
            "lumen_terminal_split_session_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mut app = App::new_for_test(Document::from_text("hello\n"), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert!(!app.terminal_visible);

        // Press Ctrl+Shift+R while Editor is focused: splits the main workspace and shows Chooser.
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let handled = app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("R".into()),
            Some(PhysicalKey::Code(KeyCode::KeyR)),
            None,
        );
        assert!(handled);
        assert!(!app.terminal_visible);
        assert!(app.workspace_is_split());
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);

        // Toggle bottom terminal drawer and press Ctrl+Shift+R while bottom Terminal is focused.
        app.execute_command(CommandId::TerminalToggle);
        assert!(app.terminal_visible);
        assert_eq!(app.focus_target, FocusTarget::Terminal);
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let handled_term = app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("R".into()),
            Some(PhysicalKey::Code(KeyCode::KeyR)),
            None,
        );
        assert!(handled_term);
        assert!(app.terminal_visible);
        assert_eq!(app.focus_target, FocusTarget::Terminal);
        assert_eq!(app.terminal_panes.len(), 2);

        // Build session state and restore it into a fresh App.
        let saved = app.build_session_state(&base);
        let saved_term = saved
            .terminal
            .as_ref()
            .expect("terminal session should be saved");
        assert!(saved_term.visible);
        assert!(saved_term.focused);

        let mut app2 = App::new_for_test(Document::from_text("hello\n"), base.clone());
        app2.editor_view.resize(1280, 720, 1.0, 1);
        app2.apply_session_state(saved);
        assert!(app2.terminal_visible);
        assert_eq!(app2.focus_target, FocusTarget::Terminal);
        assert_eq!(app2.terminal_panes.len(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn recursive_workspace_split_chooser_code_terminal_and_resplit() {
        let base = std::env::temp_dir().join(format!(
            "lumen_workspace_recursive_split_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let file_a = base.join("a.rs");
        let file_b = base.join("b.rs");
        std::fs::write(&file_a, "fn a() {}\n").unwrap();
        std::fs::write(&file_b, "fn b() {}\n").unwrap();

        let mut app = App::new_for_test(Document::open_file(&file_a).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);
        let pane_a_id = app.workspace_focused_pane_id;
        let leaf_count = |app: &App| {
            let mut ids = Vec::new();
            app.workspace_tree.leaf_ids(&mut ids);
            ids.len()
        };
        assert_eq!(leaf_count(&app), 1);

        // 1. Open file_a, press Ctrl+Shift+R -> splits into 2, new leaf is Chooser.
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("R".into()),
            Some(PhysicalKey::Code(KeyCode::KeyR)),
            None,
        ));
        assert_eq!(leaf_count(&app), 2);
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        let pane_b_id = app.workspace_focused_pane_id;
        assert_ne!(pane_b_id, pane_a_id);
        assert!(matches!(
            app.workspace_panes.get(&pane_b_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ));

        // 2. Press '1' -> opens empty untitled file in pane_b_id; opening file_b replaces it.
        app.modifiers = ModifiersState::empty();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("1"),
            Some("1")
        ));
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert!(matches!(
            app.workspace_panes.get(&pane_b_id),
            Some(WorkspacePaneKind::Code(_))
        ));
        assert!(app.active_doc().path().is_none());
        assert!(app.open_document_path(&file_b, true));
        assert_eq!(
            app.test_pane(1).unwrap().tabs.len(),
            1,
            "selecting file_b should replace the empty untitled tab"
        );
        assert_eq!(
            app.active_doc().path().and_then(|p| p.file_name()),
            file_b.file_name()
        );
        assert_eq!(
            app.buffers
                .get(app.test_pane(0).unwrap().active_buffer_id())
                .unwrap()
                .path()
                .and_then(|p| p.file_name()),
            file_a.file_name()
        );

        // 3. Press Ctrl+Shift+D from Code pane_b_id -> splits recursively into 3 leaves with Chooser.
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("D".into()),
            Some(PhysicalKey::Code(KeyCode::KeyD)),
            None,
        ));
        assert_eq!(leaf_count(&app), 3);
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        let pane_c_id = app.workspace_focused_pane_id;
        assert_ne!(pane_c_id, pane_b_id);

        // Press '2' -> spawns a Terminal leaf in pane_c_id.
        app.modifiers = ModifiersState::empty();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            key_char("2"),
            Some("2")
        ));
        assert_eq!(app.focus_target, FocusTarget::WorkspaceTerminal);
        assert!(matches!(
            app.workspace_panes.get(&pane_c_id),
            Some(WorkspacePaneKind::Terminal(_))
        ));

        // 4. Press Ctrl+Shift+R from WorkspaceTerminal pane_c_id -> splits into 4 leaves with Chooser.
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("R".into()),
            Some(PhysicalKey::Code(KeyCode::KeyR)),
            None,
        ));
        assert_eq!(leaf_count(&app), 4);
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        let pane_d_id = app.workspace_focused_pane_id;
        assert!(matches!(
            app.workspace_panes.get(&pane_d_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ));

        // 4b. Ctrl+1..4 switches focused split pane across Code, Chooser, and WorkspaceTerminal (matches Tern).
        let mut order = Vec::new();
        app.workspace_tree.leaf_ids(&mut order);
        assert_eq!(order.len(), 4);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("1"),
            None
        ));
        assert_eq!(app.workspace_focused_pane_id, order[0]);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("4"),
            None
        ));
        assert_eq!(app.workspace_focused_pane_id, order[3]);
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("3"),
            None
        ));
        assert_eq!(app.workspace_focused_pane_id, order[2]);
        assert_eq!(app.focus_target, FocusTarget::WorkspaceTerminal);
        assert!(send_key(
            &mut app,
            ModifiersState::CONTROL,
            key_char("4"),
            None
        ));
        assert_eq!(app.workspace_focused_pane_id, order[3]);
        assert_eq!(app.focus_target, FocusTarget::PaneChooser);

        // 5. Esc closes the Chooser split back to 3 leaves.
        app.modifiers = ModifiersState::empty();
        assert!(send_key(
            &mut app,
            ModifiersState::empty(),
            Key::Named(NamedKey::Escape),
            None
        ));
        assert_eq!(leaf_count(&app), 3);
        assert!(!app.workspace_panes.contains_key(&pane_d_id));

        // 6. Mouse click on a Chooser option selects Terminal (option 1).
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("R".into()),
            Some(PhysicalKey::Code(KeyCode::KeyR)),
            None,
        ));
        let pane_e_id = app.workspace_focused_pane_id;
        let mut leaves = Vec::new();
        let mut divs = Vec::new();
        app.workspace_tree.layout(
            app.editor_view.workspace_area_rect(),
            2.0,
            &mut leaves,
            &mut divs,
        );
        let leaf_e = leaves.into_iter().find(|l| l.pane_id == pane_e_id).unwrap();
        let chooser_layout =
            ChooserLayout::compute(leaf_e.rect_px, app.editor_view.scale_factor_f32());
        let opt1 = chooser_layout.options[1];
        app.handle_cursor_moved(
            (opt1[0] + opt1[2] * 0.5) as f64,
            (opt1[1] + opt1[3] * 0.5) as f64,
        );
        assert!(app.handle_left_mouse_press());
        assert_eq!(app.focus_target, FocusTarget::WorkspaceTerminal);
        assert!(matches!(
            app.workspace_panes.get(&pane_e_id),
            Some(WorkspacePaneKind::Terminal(_))
        ));

        // Ctrl+Shift+W closes the focused workspace terminal split.
        let count_before_term_close = app.workspace_leaf_ids().len();
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &key_char("W"),
            Some(PhysicalKey::Code(KeyCode::KeyW)),
            None,
        ));
        app.modifiers = ModifiersState::empty();
        assert_eq!(app.workspace_leaf_ids().len(), count_before_term_close - 1);

        // Ctrl+Shift+W closes a focused code split as well.
        app.focus_workspace_pane_id(pane_a_id);
        assert_eq!(app.focus_target, FocusTarget::Editor);
        let count_before_code_close = app.workspace_leaf_ids().len();
        assert!(count_before_code_close >= 2);
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &key_char("W"),
            Some(PhysicalKey::Code(KeyCode::KeyW)),
            None,
        ));
        app.modifiers = ModifiersState::empty();
        assert_eq!(app.workspace_leaf_ids().len(), count_before_code_close - 1);

        // Close remaining splits down to 1, then Ctrl+Shift+W requests quitting the program.
        while app.workspace_is_split() {
            assert!(app.close_active_pane());
        }
        assert_eq!(app.workspace_leaf_ids().len(), 1);
        assert!(!app.quit_requested);
        app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &key_char("W"),
            Some(PhysicalKey::Code(KeyCode::KeyW)),
            None,
        ));
        app.modifiers = ModifiersState::empty();
        assert!(app.quit_requested);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn f11_toggles_window_fullscreen() {
        let mut app = App::new_for_test(Document::new(), std::env::temp_dir());
        assert!(!app.window_fullscreen);

        // Press F11 in editor context -> enters fullscreen.
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Named(NamedKey::F11),
            Some(PhysicalKey::Code(KeyCode::F11)),
            None,
        ));
        assert!(app.window_fullscreen);

        // Press F11 again -> exits fullscreen.
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Named(NamedKey::F11),
            Some(PhysicalKey::Code(KeyCode::F11)),
            None,
        ));
        assert!(!app.window_fullscreen);

        // Also works via CommandId::ViewToggleFullscreen.
        app.execute_command(CommandId::ViewToggleFullscreen);
        assert!(app.window_fullscreen);
        app.execute_command(CommandId::ViewToggleFullscreen);
        assert!(!app.window_fullscreen);
    }

    #[test]
    fn ctrl_l_copies_focused_file_path() {
        let base =
            std::env::temp_dir().join(format!("lumen_copy_path_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_a = base.join("alpha.txt");
        let file_b = base.join("beta.txt");
        std::fs::write(&file_a, "alpha").unwrap();
        std::fs::write(&file_b, "beta").unwrap();

        let doc = Document::open_file(&file_a).unwrap();
        let mut app = App::new_for_test(doc, base.clone());
        let ctrl_l =
            lumen_core::KeyChord::new(true, false, false, false, lumen_core::KeyToken::Char('l'));

        // Keymap scopes Ctrl+L to Editor and Sidebar, leaving Terminal free.
        assert_eq!(
            app.keymap.lookup(ctrl_l, lumen_core::KeyContext::Editor),
            Some(CommandId::FileCopyPath)
        );
        assert_eq!(
            app.keymap.lookup(ctrl_l, lumen_core::KeyContext::Sidebar),
            Some(CommandId::FileCopyPath)
        );
        assert_eq!(
            app.keymap.lookup(ctrl_l, lumen_core::KeyContext::Terminal),
            None
        );

        // Focused on editor document -> returns file_a path.
        app.focus_target = FocusTarget::Editor;
        assert_eq!(app.focused_file_path(), Some(file_a.clone()));
        app.modifiers = ModifiersState::CONTROL;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("l".into()),
            Some(PhysicalKey::Code(KeyCode::KeyL)),
            None,
        ));
        app.modifiers = ModifiersState::empty();
        assert_eq!(
            app.status_flash.as_ref().map(|f| f.message.as_str()),
            Some(format!("Copied path: {}", file_a.display()).as_str())
        );

        // Focused on sidebar file tree -> returns selected row path (file_b).
        app.file_tree = FileTree::new(base.clone());
        let beta_idx = app
            .file_tree
            .rows()
            .iter()
            .position(|r| r.path == file_b)
            .expect("beta.txt in file tree");
        while app.file_tree.selected_index() < beta_idx {
            app.file_tree.move_down();
        }
        app.focus_target = FocusTarget::SidebarFiles;
        assert_eq!(app.focused_file_path(), Some(file_b.clone()));
        app.modifiers = ModifiersState::CONTROL;
        assert!(app.handle_key_input_with_physical(
            ElementState::Pressed,
            &Key::Character("l".into()),
            Some(PhysicalKey::Code(KeyCode::KeyL)),
            None,
        ));
        app.modifiers = ModifiersState::empty();
        assert_eq!(
            app.status_flash.as_ref().map(|f| f.message.as_str()),
            Some(format!("Copied path: {}", file_b.display()).as_str())
        );

        // Untitled buffer in editor -> flashes "No file path to copy".
        app.focus_target = FocusTarget::Editor;
        app.new_untitled_tab();
        assert_eq!(app.focused_file_path(), None);
        app.copy_focused_file_path();
        assert_eq!(
            app.status_flash.as_ref().map(|f| f.message.as_str()),
            Some("No file path to copy")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn open_document_replaces_empty_untitled_in_split_and_keeps_non_empty() {
        let base =
            std::env::temp_dir().join(format!("lumen_app_replace_untitled_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let file_a = base.join("a.rs");
        let file_b = base.join("b.rs");
        let file_c = base.join("c.rs");
        std::fs::write(&file_a, "fn a() {}\n").unwrap();
        std::fs::write(&file_b, "fn b() {}\n").unwrap();
        std::fs::write(&file_c, "fn c() {}\n").unwrap();

        let mut app = App::new_for_test(Document::open_file(&file_a).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);

        // Split and select Code -> starts with a single empty untitled tab.
        app.split_pane(SplitAxis::Vertical);
        assert!(app.choose_workspace_pane_kind(0));
        assert_eq!(app.test_pane(1).unwrap().tabs.len(), 1);
        assert!(app.active_doc().path().is_none());

        // Type then delete everything so the untitled buffer is empty again, then open file_b:
        // it should replace the empty untitled tab.
        let id_u1 = app.active_buffer_id();
        app.buffers.get_mut(id_u1).unwrap().insert_str("x");
        app.buffers.get_mut(id_u1).unwrap().backspace();
        assert_eq!(app.active_doc().len_chars(), 0);
        assert!(app.open_document_path(&file_b, true));
        assert_eq!(app.test_pane(1).unwrap().tabs.len(), 1);
        assert_eq!(
            app.active_doc().path().and_then(|p| p.file_name()),
            file_b.file_name()
        );

        // With multiple tabs in the split ([file_b, empty untitled]), opening file_c
        // replaces the active empty untitled tab in place instead of adding a 3rd tab.
        app.new_untitled_tab();
        assert_eq!(app.test_pane(1).unwrap().tabs.len(), 2);
        assert!(app.active_doc().path().is_none());
        assert!(app.open_document_path(&file_c, true));
        assert_eq!(app.test_pane(1).unwrap().tabs.len(), 2);
        assert_eq!(app.test_pane(1).unwrap().active_tab, 1);
        assert_eq!(
            app.active_doc().path().and_then(|p| p.file_name()),
            file_c.file_name()
        );

        // If the untitled tab is non-empty, opening a file keeps it and opens a new tab.
        app.new_untitled_tab();
        let id_u3 = app.active_buffer_id();
        app.buffers.get_mut(id_u3).unwrap().insert_str("draft");
        assert!(app.open_document_path(&file_a, true));
        assert_eq!(app.test_pane(1).unwrap().tabs.len(), 4);
        assert_eq!(
            app.buffers
                .get(app.test_pane(1).unwrap().tabs[2])
                .unwrap()
                .text(),
            "draft"
        );
        assert_eq!(
            app.active_doc().path().and_then(|p| p.file_name()),
            file_a.file_name()
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn session_preserves_recursive_split_tree_and_pane_types() {
        let base =
            std::env::temp_dir().join(format!("lumen_ui_recursive_session_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file_a = base.join("a.rs");
        std::fs::write(&file_a, "fn a() {}\n").unwrap();

        let mut app = App::new_for_test(Document::open_file(&file_a).unwrap(), base.clone());
        app.editor_view.resize(1280, 720, 1.0, 1);

        // Create a 3-pane recursive split: Vertical(Code[1], Horizontal(Chooser[2], Chooser[3])).
        app.split_pane(SplitAxis::Vertical);
        let pane_2 = app.workspace_focused_pane_id;
        app.workspace_panes.insert(
            pane_2,
            WorkspacePaneKind::Chooser {
                selected_index: 1,
                hovered_index: None,
            },
        );
        app.split_pane(SplitAxis::Horizontal);
        let pane_3 = app.workspace_focused_pane_id;
        app.workspace_panes.insert(
            pane_3,
            WorkspacePaneKind::Chooser {
                selected_index: 0,
                hovered_index: None,
            },
        );
        app.workspace_tree.set_ratio_at_path(&[], 0.4);
        app.focus_target = FocusTarget::PaneChooser;

        let saved = app.build_session_state(&base);
        assert!(saved.workspace_tree.is_some());
        assert_eq!(saved.focused_pane_id, Some(pane_3 as usize));

        // Restore into a fresh app instance (simulating switching away and back).
        let mut restored = App::new_for_test(Document::new(), base.clone());
        restored.apply_session_state(saved);

        let mut leaf_ids = Vec::new();
        restored.workspace_tree.leaf_ids(&mut leaf_ids);
        assert_eq!(leaf_ids.len(), 3);
        match &restored.workspace_tree {
            WorkspaceSplitNode::Split {
                axis: SplitAxis::Vertical,
                ratio,
                first,
                second,
            } => {
                assert!((ratio - 0.4).abs() < 0.001);
                assert!(matches!(first.as_ref(), WorkspaceSplitNode::Leaf(_)));
                assert!(matches!(
                    second.as_ref(),
                    WorkspaceSplitNode::Split {
                        axis: SplitAxis::Horizontal,
                        ..
                    }
                ));
            }
            other => panic!("expected recursive Split tree, got {other:?}"),
        }
        assert!(matches!(
            restored.workspace_panes.get(&leaf_ids[0]),
            Some(WorkspacePaneKind::Code(_))
        ));
        assert!(matches!(
            restored.workspace_panes.get(&leaf_ids[1]),
            Some(WorkspacePaneKind::Chooser {
                selected_index: 1,
                ..
            })
        ));
        assert!(matches!(
            restored.workspace_panes.get(&leaf_ids[2]),
            Some(WorkspacePaneKind::Chooser {
                selected_index: 0,
                ..
            })
        ));
        assert_eq!(restored.workspace_focused_pane_id, leaf_ids[2]);
        assert_eq!(restored.focus_target, FocusTarget::PaneChooser);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn apply_session_state_chooser_only_keeps_fallback_buffer() {
        let base =
            std::env::temp_dir().join(format!("lumen_session_chooser_only_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&base);

        let mut app = App::new_for_test(Document::new(), base.clone());
        app.show_initial_chooser();
        let saved = app.build_session_state(&base);

        let mut restored = App::new_for_test(Document::new(), base.clone());
        restored.apply_session_state(saved);

        assert!(matches!(
            restored
                .workspace_panes
                .get(&restored.workspace_focused_pane_id),
            Some(WorkspacePaneKind::Chooser { .. })
        ));
        assert_eq!(restored.focus_target, FocusTarget::PaneChooser);
        assert!(
            !restored.buffers.buffer_ids().is_empty(),
            "fallback buffer must remain when restored workspace has no code pane"
        );
        // Must not panic when querying active_buffer_id().
        let _ = restored.active_buffer_id();

        let _ = std::fs::remove_dir_all(&base);
    }
}
