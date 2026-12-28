use std::fmt;
use std::path::PathBuf;

use lumen_core::recent_workspaces::RecentWorkspaceEntry;
use lumen_core::{
    CommandId, CommandMatch, CommandMatcher, OutlineSymbol, SearchMatch, ThemePresetInfo,
    WorkspaceIndex, list_theme_presets, parse_line_col_target,
};
use lumen_lsp::WorkspaceSymbolItem;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::editor_view::LINE_HEIGHT_LOGICAL;
use crate::recent_workspaces_ui::{RecentWorkspacesAction, RecentWorkspacesState};

pub const MAX_PALETTE_RESULTS: usize = 10;
const SEARCH_FETCH_LIMIT: usize = 50;

const PALETTE_PAD_X_LOGICAL: f32 = 12.0;
const PALETTE_PAD_Y_LOGICAL: f32 = 8.0;
const PALETTE_INPUT_AREA_LOGICAL: f32 = PALETTE_PAD_Y_LOGICAL + LINE_HEIGHT_LOGICAL + 6.0;
const PALETTE_LIST_TOP_PAD_LOGICAL: f32 = 4.0;
const PALETTE_BOTTOM_PAD_LOGICAL: f32 = 8.0;
const PALETTE_CHROME_LOGICAL: f32 =
    PALETTE_INPUT_AREA_LOGICAL + PALETTE_LIST_TOP_PAD_LOGICAL + PALETTE_BOTTOM_PAD_LOGICAL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Files,
    Commands,
    GoToLine,
    Symbols,
    WorkspaceSymbols,
    RecentWorkspaces,
    Themes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    None,
    Redraw,
    OpenFile(PathBuf),
    ExecuteCommand(CommandId),
    GoToLine {
        line: usize,
        col: Option<usize>,
    },
    OpenSymbol {
        line: usize,
        col_utf16: u32,
    },
    OpenWorkspaceSymbol {
        path: PathBuf,
        line: usize,
        col: usize,
    },
    OpenRecentWorkspace(PathBuf),
    PreviewTheme(&'static str),
    CommitTheme(&'static str),
    RevertTheme,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteLayout {
    pub panel_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub divider_rect_px: [f32; 4],
    pub selected_bar_rect_px: Option<[f32; 4]>,
    pub input_text_origin_px: [f32; 2],
    pub input_text_max_w_px: f32,
    pub list_origin_px: [f32; 2],
    pub list_row_height_px: f32,
    pub panel_bounds_px: [i32; 4],
}

pub struct PaletteState {
    open: bool,
    mode: PaletteMode,
    query: String,
    entered_commands_via_gt: bool,
    entered_goto_line_via_colon: bool,
    entered_symbols_via_at: bool,
    entered_workspace_symbols_via_hash: bool,
    allow_gt_mode_switch: bool,
    file_matches: Vec<SearchMatch>,
    command_matches: Vec<CommandMatch>,
    theme_matches: Vec<&'static ThemePresetInfo>,
    symbols: Vec<OutlineSymbol>,
    symbol_matches: Vec<usize>,
    symbols_loading: bool,
    symbols_hint: Option<String>,
    workspace_symbols: Vec<WorkspaceSymbolItem>,
    workspace_symbol_matches: Vec<usize>,
    workspace_symbols_loading: bool,
    workspace_symbols_hint: Option<String>,
    recent_entries: Vec<RecentWorkspaceEntry>,
    recent_workspaces: RecentWorkspacesState,
    command_matcher: CommandMatcher,
    selected: usize,
    scroll_offset: usize,
    visible_rows_limit: usize,
}

impl fmt::Debug for PaletteState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaletteState")
            .field("open", &self.open)
            .field("mode", &self.mode)
            .field("query", &self.query)
            .field("entered_commands_via_gt", &self.entered_commands_via_gt)
            .field(
                "entered_goto_line_via_colon",
                &self.entered_goto_line_via_colon,
            )
            .field("entered_symbols_via_at", &self.entered_symbols_via_at)
            .field(
                "entered_workspace_symbols_via_hash",
                &self.entered_workspace_symbols_via_hash,
            )
            .field("allow_gt_mode_switch", &self.allow_gt_mode_switch)
            .field("file_matches", &self.file_matches)
            .field("command_matches", &self.command_matches)
            .field(
                "theme_matches",
                &self.theme_matches.iter().map(|t| t.id).collect::<Vec<_>>(),
            )
            .field("symbol_matches", &self.symbol_matches)
            .field("workspace_symbol_matches", &self.workspace_symbol_matches)
            .field("recent_entries_len", &self.recent_entries.len())
            .field("selected", &self.selected)
            .field("scroll_offset", &self.scroll_offset)
            .field("visible_rows_limit", &self.visible_rows_limit)
            .finish()
    }
}

impl Clone for PaletteState {
    fn clone(&self) -> Self {
        Self {
            open: self.open,
            mode: self.mode,
            query: self.query.clone(),
            entered_commands_via_gt: self.entered_commands_via_gt,
            entered_goto_line_via_colon: self.entered_goto_line_via_colon,
            entered_symbols_via_at: self.entered_symbols_via_at,
            entered_workspace_symbols_via_hash: self.entered_workspace_symbols_via_hash,
            allow_gt_mode_switch: self.allow_gt_mode_switch,
            file_matches: self.file_matches.clone(),
            command_matches: self.command_matches.clone(),
            theme_matches: self.theme_matches.clone(),
            symbols: self.symbols.clone(),
            symbol_matches: self.symbol_matches.clone(),
            symbols_loading: self.symbols_loading,
            symbols_hint: self.symbols_hint.clone(),
            workspace_symbols: self.workspace_symbols.clone(),
            workspace_symbol_matches: self.workspace_symbol_matches.clone(),
            workspace_symbols_loading: self.workspace_symbols_loading,
            workspace_symbols_hint: self.workspace_symbols_hint.clone(),
            recent_entries: self.recent_entries.clone(),
            recent_workspaces: self.recent_workspaces.clone(),
            command_matcher: CommandMatcher::new(),
            selected: self.selected,
            scroll_offset: self.scroll_offset,
            visible_rows_limit: self.visible_rows_limit,
        }
    }
}

impl Default for PaletteState {
    fn default() -> Self {
        Self::new()
    }
}

impl PaletteState {
    pub fn new() -> Self {
        Self {
            open: false,
            mode: PaletteMode::Files,
            query: String::new(),
            entered_commands_via_gt: false,
            entered_goto_line_via_colon: false,
            entered_symbols_via_at: false,
            entered_workspace_symbols_via_hash: false,
            allow_gt_mode_switch: true,
            file_matches: Vec::new(),
            command_matches: Vec::new(),
            theme_matches: Vec::new(),
            symbols: Vec::new(),
            symbol_matches: Vec::new(),
            symbols_loading: false,
            symbols_hint: None,
            workspace_symbols: Vec::new(),
            workspace_symbol_matches: Vec::new(),
            workspace_symbols_loading: false,
            workspace_symbols_hint: None,
            recent_entries: Vec::new(),
            recent_workspaces: RecentWorkspacesState::new(),
            command_matcher: CommandMatcher::new(),
            selected: 0,
            scroll_offset: 0,
            visible_rows_limit: MAX_PALETTE_RESULTS,
        }
    }

    pub fn new_quick_open_compat() -> Self {
        let mut state = Self::new();
        state.allow_gt_mode_switch = false;
        state
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn mode(&self) -> PaletteMode {
        self.mode
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn entered_commands_via_gt(&self) -> bool {
        self.entered_commands_via_gt
    }

    pub fn file_matches(&self) -> &[SearchMatch] {
        &self.file_matches
    }

    pub fn command_matches(&self) -> &[CommandMatch] {
        &self.command_matches
    }

    pub fn theme_matches(&self) -> &[&'static ThemePresetInfo] {
        &self.theme_matches
    }

    pub fn selected_theme(&self) -> Option<&'static ThemePresetInfo> {
        self.theme_matches.get(self.selected).copied()
    }

    pub fn symbol_matches(&self) -> &[usize] {
        &self.symbol_matches
    }

    pub fn selected_symbol(&self) -> Option<&OutlineSymbol> {
        self.symbol_matches
            .get(self.selected)
            .and_then(|idx| self.symbols.get(*idx))
    }

    pub fn symbol_at(&self, idx: usize) -> Option<&OutlineSymbol> {
        self.symbols.get(idx)
    }

    pub fn raw_symbols(&self) -> &[OutlineSymbol] {
        &self.symbols
    }

    pub fn symbols_loading(&self) -> bool {
        self.symbols_loading
    }

    pub fn symbols_hint(&self) -> Option<&str> {
        self.symbols_hint.as_deref()
    }

    pub fn set_symbols(&mut self, symbols: Vec<OutlineSymbol>) {
        self.symbols = symbols;
        self.symbols_loading = false;
        self.symbols_hint = None;
        if self.mode == PaletteMode::Symbols {
            self.refresh_matches_no_index();
        }
    }

    pub fn set_symbols_loading(&mut self, loading: bool) {
        self.symbols_loading = loading;
        if loading {
            self.symbols_hint = None;
        }
    }

    pub fn set_symbols_hint(&mut self, hint: Option<String>) {
        self.symbols_hint = hint;
        self.symbols_loading = false;
    }

    pub fn workspace_symbol_matches(&self) -> &[usize] {
        &self.workspace_symbol_matches
    }

    pub fn selected_workspace_symbol(&self) -> Option<&WorkspaceSymbolItem> {
        self.workspace_symbol_matches
            .get(self.selected)
            .and_then(|idx| self.workspace_symbols.get(*idx))
    }

    pub fn workspace_symbol_at(&self, idx: usize) -> Option<&WorkspaceSymbolItem> {
        self.workspace_symbols.get(idx)
    }

    pub fn raw_workspace_symbols(&self) -> &[WorkspaceSymbolItem] {
        &self.workspace_symbols
    }

    pub fn workspace_symbols_loading(&self) -> bool {
        self.workspace_symbols_loading
    }

    pub fn workspace_symbols_hint(&self) -> Option<&str> {
        self.workspace_symbols_hint.as_deref()
    }

    pub fn set_workspace_symbols(&mut self, symbols: Vec<WorkspaceSymbolItem>) {
        self.workspace_symbols = symbols;
        self.workspace_symbols_loading = false;
        self.workspace_symbols_hint = None;
        if self.mode == PaletteMode::WorkspaceSymbols {
            self.refresh_matches_no_index();
        }
    }

    pub fn set_workspace_symbols_loading(&mut self, loading: bool) {
        self.workspace_symbols_loading = loading;
        if loading {
            self.workspace_symbols_hint = None;
        }
    }

    pub fn set_workspace_symbols_hint(&mut self, hint: Option<String>) {
        self.workspace_symbols_hint = hint;
        self.workspace_symbols_loading = false;
    }

    pub fn set_recent_workspaces(&mut self, entries: Vec<RecentWorkspaceEntry>) {
        self.recent_entries = entries.clone();
        if self.open && self.mode == PaletteMode::RecentWorkspaces {
            self.recent_workspaces.set_entries(entries);
            self.selected = self.recent_workspaces.selected();
            self.scroll_offset = self.recent_workspaces.scroll_offset();
        }
    }

    pub fn recent_workspaces(&self) -> &RecentWorkspacesState {
        &self.recent_workspaces
    }

    pub fn recent_workspaces_mut(&mut self) -> &mut RecentWorkspacesState {
        &mut self.recent_workspaces
    }

    pub fn visible_recent_workspaces(
        &self,
        max_rows: usize,
    ) -> (usize, Vec<&RecentWorkspaceEntry>) {
        let filtered = self.recent_workspaces.filtered_entries();
        if filtered.is_empty() {
            return (0, Vec::new());
        }
        let (start, end) = self.window_range(filtered.len(), max_rows);
        (start, filtered[start..end].to_vec())
    }

    pub fn entered_via_prefix(&self) -> bool {
        match self.mode {
            PaletteMode::Commands => self.entered_commands_via_gt,
            PaletteMode::GoToLine => self.entered_goto_line_via_colon,
            PaletteMode::Symbols => self.entered_symbols_via_at,
            PaletteMode::WorkspaceSymbols => self.entered_workspace_symbols_via_hash,
            PaletteMode::Files | PaletteMode::RecentWorkspaces | PaletteMode::Themes => false,
        }
    }

    pub fn goto_line_target(&self) -> Result<(usize, Option<usize>), &'static str> {
        parse_line_col_target(&self.query)
    }

    pub fn goto_line_hint(&self, total_lines: usize) -> (String, bool) {
        let bounds = total_lines.max(1);
        let text = format!("Lines: 1..{bounds}  (line or line:col)");
        let is_invalid =
            !self.query.trim().is_empty() && parse_line_col_target(&self.query).is_err();
        (text, is_invalid)
    }

    pub fn match_count(&self) -> usize {
        match self.mode {
            PaletteMode::Files => self.file_matches.len(),
            PaletteMode::Commands => self.command_matches.len(),
            PaletteMode::GoToLine => 0,
            PaletteMode::Symbols => self.symbol_matches.len(),
            PaletteMode::WorkspaceSymbols => self.workspace_symbol_matches.len(),
            PaletteMode::Themes => self.theme_matches.len(),
            PaletteMode::RecentWorkspaces => self.recent_workspaces.match_count(),
        }
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn visible_rows_limit(&self) -> usize {
        self.visible_rows_limit
    }

    pub fn open(&mut self, mode: PaletteMode, index: &mut WorkspaceIndex) {
        self.open = true;
        self.mode = mode;
        self.query.clear();
        self.entered_commands_via_gt = false;
        self.entered_goto_line_via_colon = false;
        self.entered_symbols_via_at = false;
        self.entered_workspace_symbols_via_hash = false;
        if mode != PaletteMode::Symbols {
            self.symbols_loading = false;
            self.symbols_hint = None;
        }
        if mode != PaletteMode::WorkspaceSymbols {
            self.workspace_symbols_loading = false;
            self.workspace_symbols_hint = None;
        }
        if mode == PaletteMode::RecentWorkspaces {
            self.recent_workspaces.open(self.recent_entries.clone());
            self.recent_workspaces
                .set_visible_rows_limit(self.visible_rows_limit);
        } else {
            self.recent_workspaces.close();
        }
        self.selected = 0;
        self.scroll_offset = 0;
        self.refresh_matches(index);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.entered_commands_via_gt = false;
        self.entered_goto_line_via_colon = false;
        self.entered_symbols_via_at = false;
        self.entered_workspace_symbols_via_hash = false;
        self.symbols_loading = false;
        self.workspace_symbols_loading = false;
        self.recent_workspaces.close();
        self.file_matches = Vec::new();
        self.command_matches = Vec::new();
        self.theme_matches = Vec::new();
        self.symbol_matches = Vec::new();
        self.workspace_symbol_matches = Vec::new();
    }

    pub fn toggle_mode(
        &mut self,
        target_mode: PaletteMode,
        index: &mut WorkspaceIndex,
    ) -> PaletteAction {
        if !self.open || self.mode != target_mode {
            self.open(target_mode, index);
            PaletteAction::Redraw
        } else {
            self.close();
            PaletteAction::Closed
        }
    }

    pub fn max_visible_rows(screen_h_px: f32, scale_factor: f32) -> usize {
        if !screen_h_px.is_finite() || screen_h_px <= 0.0 {
            return 1;
        }
        let scale = sanitize_scale(scale_factor);
        let screen_h_logical = screen_h_px / scale;
        let y_logical = (screen_h_logical * 0.14).max(16.0);
        let available_h = screen_h_logical - y_logical - 16.0;
        let list_h = (available_h - PALETTE_CHROME_LOGICAL).max(0.0);
        let rows = (list_h / LINE_HEIGHT_LOGICAL).floor() as usize;
        rows.clamp(1, MAX_PALETTE_RESULTS)
    }

    pub fn set_visible_rows_limit(&mut self, max_rows: usize) {
        self.visible_rows_limit = max_rows.clamp(1, MAX_PALETTE_RESULTS);
        self.recent_workspaces
            .set_visible_rows_limit(self.visible_rows_limit);
        self.ensure_selected_in_view(self.visible_rows_limit);
    }

    pub fn visible_matches(&self) -> &[SearchMatch] {
        self.visible_window(self.visible_rows_limit).1
    }

    pub fn visible_command_matches(&self) -> &[CommandMatch] {
        self.visible_command_window(self.visible_rows_limit).1
    }

    pub fn visible_window(&self, max_rows: usize) -> (usize, &[SearchMatch]) {
        if self.file_matches.is_empty() {
            return (0, &[]);
        }
        let (start, end) = self.window_range(self.file_matches.len(), max_rows);
        (start, &self.file_matches[start..end])
    }

    pub fn visible_command_window(&self, max_rows: usize) -> (usize, &[CommandMatch]) {
        if self.command_matches.is_empty() {
            return (0, &[]);
        }
        let (start, end) = self.window_range(self.command_matches.len(), max_rows);
        (start, &self.command_matches[start..end])
    }

    pub fn visible_symbol_window(&self, max_rows: usize) -> (usize, &[usize]) {
        if self.symbol_matches.is_empty() {
            return (0, &[]);
        }
        let (start, end) = self.window_range(self.symbol_matches.len(), max_rows);
        (start, &self.symbol_matches[start..end])
    }

    pub fn visible_workspace_symbol_window(&self, max_rows: usize) -> (usize, &[usize]) {
        if self.workspace_symbol_matches.is_empty() {
            return (0, &[]);
        }
        let (start, end) = self.window_range(self.workspace_symbol_matches.len(), max_rows);
        (start, &self.workspace_symbol_matches[start..end])
    }

    pub fn visible_theme_window(&self, max_rows: usize) -> (usize, &[&'static ThemePresetInfo]) {
        if self.theme_matches.is_empty() {
            return (0, &[]);
        }
        let (start, end) = self.window_range(self.theme_matches.len(), max_rows);
        (start, &self.theme_matches[start..end])
    }

    pub fn handle_escape(&mut self) -> PaletteAction {
        let was_themes = self.mode == PaletteMode::Themes;
        self.close();
        if was_themes {
            PaletteAction::RevertTheme
        } else {
            PaletteAction::Closed
        }
    }

    pub fn hit_test_row(
        &self,
        layout: &PaletteLayout,
        x_px: f32,
        y_px: f32,
        max_rows: usize,
    ) -> Option<usize> {
        let count = self.match_count();
        if count == 0 || max_rows == 0 {
            return None;
        }
        let [px, _py, pw, _ph] = layout.panel_rect_px;
        if x_px < px || x_px >= px + pw {
            return None;
        }
        let list_y = layout.list_origin_px[1];
        let row_h = layout.list_row_height_px.max(1.0);
        if y_px < list_y {
            return None;
        }
        let rel_row = ((y_px - list_y) / row_h).floor() as usize;
        let displayed = count.min(max_rows);
        if rel_row >= displayed {
            return None;
        }
        let scroll = self.effective_scroll_offset(count, max_rows);
        let idx = scroll + rel_row;
        (idx < count).then_some(idx)
    }

    pub fn select_index(&mut self, idx: usize) -> PaletteAction {
        let count = self.match_count();
        if count == 0 || idx >= count {
            return PaletteAction::None;
        }
        self.selected = idx;
        self.ensure_selected_in_view(self.visible_rows_limit);
        if self.mode == PaletteMode::RecentWorkspaces {
            let _ = self.recent_workspaces.select_index(idx);
            self.selected = self.recent_workspaces.selected();
            self.scroll_offset = self.recent_workspaces.scroll_offset();
        }
        if self.mode == PaletteMode::Themes
            && let Some(preset) = self.selected_theme()
        {
            return PaletteAction::PreviewTheme(preset.id);
        }
        PaletteAction::Redraw
    }

    pub fn scroll_selection_by(&mut self, delta: isize) -> PaletteAction {
        let count = self.match_count();
        if count == 0 || delta == 0 {
            return PaletteAction::None;
        }
        let next = if delta < 0 {
            self.selected.saturating_sub(delta.unsigned_abs())
        } else {
            self.selected
                .saturating_add(delta as usize)
                .min(count.saturating_sub(1))
        };
        if next == self.selected {
            return PaletteAction::None;
        }
        self.selected = next;
        self.ensure_selected_in_view(self.visible_rows_limit);
        if self.mode == PaletteMode::RecentWorkspaces {
            let _ = self.recent_workspaces.select_index(next);
            self.selected = self.recent_workspaces.selected();
            self.scroll_offset = self.recent_workspaces.scroll_offset();
        }
        if self.mode == PaletteMode::Themes
            && let Some(preset) = self.selected_theme()
        {
            return PaletteAction::PreviewTheme(preset.id);
        }
        PaletteAction::Redraw
    }

    pub fn handle_move_up(&mut self) -> PaletteAction {
        if self.mode == PaletteMode::RecentWorkspaces {
            return match self.recent_workspaces.handle_move_up() {
                RecentWorkspacesAction::Redraw => {
                    self.selected = self.recent_workspaces.selected();
                    self.scroll_offset = self.recent_workspaces.scroll_offset();
                    PaletteAction::Redraw
                }
                _ => PaletteAction::None,
            };
        }
        if self.match_count() == 0 {
            return PaletteAction::None;
        }
        if self.selected > 0 {
            self.selected -= 1;
            self.ensure_selected_in_view(self.visible_rows_limit);
        }
        if self.mode == PaletteMode::Themes
            && let Some(preset) = self.selected_theme()
        {
            return PaletteAction::PreviewTheme(preset.id);
        }
        PaletteAction::Redraw
    }

    pub fn handle_move_down(&mut self) -> PaletteAction {
        if self.mode == PaletteMode::RecentWorkspaces {
            return match self.recent_workspaces.handle_move_down() {
                RecentWorkspacesAction::Redraw => {
                    self.selected = self.recent_workspaces.selected();
                    self.scroll_offset = self.recent_workspaces.scroll_offset();
                    PaletteAction::Redraw
                }
                _ => PaletteAction::None,
            };
        }
        let count = self.match_count();
        if count == 0 {
            return PaletteAction::None;
        }
        if self.selected + 1 < count {
            self.selected += 1;
            self.ensure_selected_in_view(self.visible_rows_limit);
        }
        if self.mode == PaletteMode::Themes
            && let Some(preset) = self.selected_theme()
        {
            return PaletteAction::PreviewTheme(preset.id);
        }
        PaletteAction::Redraw
    }

    pub fn handle_enter(&mut self) -> PaletteAction {
        let action = match self.mode {
            PaletteMode::Files => self
                .file_matches
                .get(self.selected)
                .map(|m| PaletteAction::OpenFile(m.path.clone()))
                .unwrap_or(PaletteAction::Closed),
            PaletteMode::Commands => self
                .command_matches
                .get(self.selected)
                .map(|m| PaletteAction::ExecuteCommand(m.entry.id))
                .unwrap_or(PaletteAction::Closed),
            PaletteMode::GoToLine => match parse_line_col_target(&self.query) {
                Ok((line, col)) => {
                    self.close();
                    return PaletteAction::GoToLine { line, col };
                }
                Err(_) => return PaletteAction::None,
            },
            PaletteMode::Symbols => match self.selected_symbol().cloned() {
                Some(sym) => {
                    self.close();
                    return PaletteAction::OpenSymbol {
                        line: sym.line,
                        col_utf16: sym.utf16_col,
                    };
                }
                None => return PaletteAction::None,
            },
            PaletteMode::WorkspaceSymbols => match self.selected_workspace_symbol().cloned() {
                Some(sym) => {
                    self.close();
                    return PaletteAction::OpenWorkspaceSymbol {
                        path: sym.target.path,
                        line: sym.target.line,
                        col: sym.target.col,
                    };
                }
                None => return PaletteAction::None,
            },
            PaletteMode::Themes => self
                .selected_theme()
                .map(|preset| PaletteAction::CommitTheme(preset.id))
                .unwrap_or(PaletteAction::RevertTheme),
            PaletteMode::RecentWorkspaces => match self.recent_workspaces.handle_enter() {
                RecentWorkspacesAction::OpenWorkspace(path) => {
                    PaletteAction::OpenRecentWorkspace(path)
                }
                RecentWorkspacesAction::Closed => PaletteAction::Closed,
                _ => return PaletteAction::None,
            },
        };
        self.close();
        action
    }

    pub fn handle_backspace(&mut self, index: &mut WorkspaceIndex) -> PaletteAction {
        if self.mode == PaletteMode::RecentWorkspaces {
            let act = self.recent_workspaces.handle_backspace();
            self.query = self.recent_workspaces.query().to_string();
            self.selected = self.recent_workspaces.selected();
            self.scroll_offset = self.recent_workspaces.scroll_offset();
            return match act {
                RecentWorkspacesAction::Redraw => PaletteAction::Redraw,
                _ => PaletteAction::None,
            };
        }
        if self.query.is_empty()
            && self.entered_via_prefix()
            && matches!(
                self.mode,
                PaletteMode::Commands
                    | PaletteMode::GoToLine
                    | PaletteMode::Symbols
                    | PaletteMode::WorkspaceSymbols
            )
        {
            self.mode = PaletteMode::Files;
            self.entered_commands_via_gt = false;
            self.entered_goto_line_via_colon = false;
            self.entered_symbols_via_at = false;
            self.entered_workspace_symbols_via_hash = false;
            self.refresh_matches(index);
            return PaletteAction::Redraw;
        }
        if self.query.pop().is_none() {
            return PaletteAction::None;
        }
        self.refresh_matches(index);
        if self.mode == PaletteMode::Themes
            && let Some(preset) = self.selected_theme()
        {
            return PaletteAction::PreviewTheme(preset.id);
        }
        PaletteAction::Redraw
    }

    pub fn handle_text(&mut self, text: &str, index: &mut WorkspaceIndex) -> PaletteAction {
        let mut filtered = String::new();
        for ch in text.chars() {
            if ch >= ' ' && ch != '\x7f' {
                filtered.push(ch);
            }
        }
        if filtered.is_empty() {
            return PaletteAction::None;
        }
        if self.mode == PaletteMode::RecentWorkspaces {
            let act = self.recent_workspaces.handle_text(&filtered);
            self.query = self.recent_workspaces.query().to_string();
            self.selected = self.recent_workspaces.selected();
            self.scroll_offset = self.recent_workspaces.scroll_offset();
            return match act {
                RecentWorkspacesAction::Redraw => PaletteAction::Redraw,
                _ => PaletteAction::None,
            };
        }

        if self.allow_gt_mode_switch
            && self.mode == PaletteMode::Files
            && self.query.is_empty()
            && let Some(rest) = filtered.strip_prefix('>')
        {
            self.mode = PaletteMode::Commands;
            self.entered_commands_via_gt = true;
            self.query.push_str(rest);
            self.refresh_matches(index);
            return PaletteAction::Redraw;
        }
        if self.allow_gt_mode_switch
            && self.mode == PaletteMode::Files
            && self.query.is_empty()
            && let Some(rest) = filtered.strip_prefix(':')
        {
            self.mode = PaletteMode::GoToLine;
            self.entered_goto_line_via_colon = true;
            self.query.push_str(rest);
            self.refresh_matches(index);
            return PaletteAction::Redraw;
        }
        if self.allow_gt_mode_switch
            && self.mode == PaletteMode::Files
            && self.query.is_empty()
            && let Some(rest) = filtered.strip_prefix('@')
        {
            self.mode = PaletteMode::Symbols;
            self.entered_symbols_via_at = true;
            self.symbols_loading = false;
            self.symbols_hint = None;
            self.query.push_str(rest);
            self.refresh_matches(index);
            return PaletteAction::Redraw;
        }
        if self.allow_gt_mode_switch
            && self.mode == PaletteMode::Files
            && self.query.is_empty()
            && let Some(rest) = filtered.strip_prefix('#')
        {
            self.mode = PaletteMode::WorkspaceSymbols;
            self.entered_workspace_symbols_via_hash = true;
            self.workspace_symbols_loading = false;
            self.workspace_symbols_hint = None;
            self.query.push_str(rest);
            self.refresh_matches(index);
            return PaletteAction::Redraw;
        }

        self.query.push_str(&filtered);
        self.refresh_matches(index);
        if self.mode == PaletteMode::Themes
            && let Some(preset) = self.selected_theme()
        {
            return PaletteAction::PreviewTheme(preset.id);
        }
        PaletteAction::Redraw
    }

    pub fn layout(
        &self,
        screen_w_px: f32,
        screen_h_px: f32,
        scale_factor: f32,
    ) -> Option<PaletteLayout> {
        if !self.open
            || !screen_w_px.is_finite()
            || !screen_h_px.is_finite()
            || screen_w_px <= 0.0
            || screen_h_px <= 0.0
        {
            return None;
        }

        let scale = sanitize_scale(scale_factor);
        let screen_w_logical = screen_w_px / scale;
        let screen_h_logical = screen_h_px / scale;

        let panel_w_logical = (screen_w_logical * 0.6)
            .clamp(320.0, 680.0)
            .min((screen_w_logical - 24.0).max(160.0))
            .min(screen_w_logical);
        let x_logical = ((screen_w_logical - panel_w_logical) * 0.5).max(0.0);
        let y_logical = (screen_h_logical * 0.14).max(16.0);

        let max_rows = Self::max_visible_rows(screen_h_px, scale);
        let count = self.match_count();
        let displayed_rows = if self.mode == PaletteMode::GoToLine {
            0
        } else if count == 0 {
            1
        } else {
            count.min(max_rows).max(1)
        };
        let panel_h_logical = PALETTE_CHROME_LOGICAL + displayed_rows as f32 * LINE_HEIGHT_LOGICAL;

        let panel_x_px = (x_logical * scale).round();
        let panel_y_px = (y_logical * scale).round();
        let panel_w_px = (panel_w_logical * scale).round().max(1.0);
        let panel_h_px = (panel_h_logical * scale).round().max(1.0);

        let pad_x_px = (PALETTE_PAD_X_LOGICAL * scale).round();
        let pad_y_px = (PALETTE_PAD_Y_LOGICAL * scale).round();
        let divider_y_px = panel_y_px + (PALETTE_INPUT_AREA_LOGICAL * scale).round();
        let list_top_pad_px = (PALETTE_LIST_TOP_PAD_LOGICAL * scale).round();

        let list_origin_x_px = panel_x_px + pad_x_px;
        let list_origin_y_px = divider_y_px + 1.0 + list_top_pad_px;
        let list_row_height_px = LINE_HEIGHT_LOGICAL * scale;

        let selected_bar_rect_px = if count == 0 {
            None
        } else {
            let effective_scroll = self.effective_scroll_offset(count, max_rows);
            let rel_idx = self
                .selected
                .saturating_sub(effective_scroll)
                .min(displayed_rows - 1);
            let bar_inset_px = (4.0 * scale).round();
            let bar_w_px = (panel_w_px - 2.0 * bar_inset_px).max(1.0);
            let bar_y_px = list_origin_y_px + rel_idx as f32 * list_row_height_px;
            Some([
                panel_x_px + bar_inset_px,
                bar_y_px,
                bar_w_px,
                list_row_height_px,
            ])
        };

        Some(PaletteLayout {
            panel_rect_px: [panel_x_px, panel_y_px, panel_w_px, panel_h_px],
            border_rect_px: [
                panel_x_px - 1.0,
                panel_y_px - 1.0,
                panel_w_px + 2.0,
                panel_h_px + 2.0,
            ],
            divider_rect_px: [panel_x_px, divider_y_px, panel_w_px, 1.0],
            selected_bar_rect_px,
            input_text_origin_px: [panel_x_px + pad_x_px, panel_y_px + pad_y_px],
            input_text_max_w_px: (panel_w_px - 2.0 * pad_x_px).max(1.0),
            list_origin_px: [list_origin_x_px, list_origin_y_px],
            list_row_height_px,
            panel_bounds_px: [
                panel_x_px.round() as i32,
                panel_y_px.round() as i32,
                (panel_x_px + panel_w_px).round() as i32,
                (panel_y_px + panel_h_px).round() as i32,
            ],
        })
    }

    fn refresh_matches(&mut self, index: &mut WorkspaceIndex) {
        self.refresh_matches_no_index();
        if self.mode == PaletteMode::Files {
            self.file_matches = index.search(&self.query, SEARCH_FETCH_LIMIT);
        }
    }

    fn refresh_matches_no_index(&mut self) {
        match self.mode {
            PaletteMode::Files => {}
            PaletteMode::Commands => {
                self.command_matches = self.command_matcher.search(&self.query);
            }
            PaletteMode::GoToLine => {}
            PaletteMode::Symbols => {
                let query = self.query.trim();
                if query.is_empty() {
                    self.symbol_matches = (0..self.symbols.len()).collect();
                } else {
                    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
                    let mut matcher = Matcher::new(Config::DEFAULT);
                    let mut haystack = Vec::new();
                    let mut scored: Vec<(usize, u32)> = Vec::new();
                    for (idx, sym) in self.symbols.iter().enumerate() {
                        let label = if sym.container_name.is_empty() {
                            sym.name.clone()
                        } else {
                            format!("{}::{}", sym.container_name, sym.name)
                        };
                        let hay = Utf32Str::new(&label, &mut haystack);
                        if let Some(score) = pattern.score(hay, &mut matcher) {
                            scored.push((idx, score));
                        }
                    }
                    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    self.symbol_matches = scored.into_iter().map(|(idx, _)| idx).collect();
                }
            }
            PaletteMode::Themes => {
                let query = self.query.trim();
                let presets = list_theme_presets();
                if query.is_empty() {
                    self.theme_matches = presets.iter().collect();
                } else {
                    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
                    let mut matcher = Matcher::new(Config::DEFAULT);
                    let mut haystack = Vec::new();
                    let mut scored: Vec<(&'static ThemePresetInfo, u32)> = Vec::new();
                    for preset in presets {
                        let tag = if preset.is_light { "light" } else { "dark" };
                        let label = format!("{} {} {}", preset.display_name, preset.id, tag);
                        let hay = Utf32Str::new(&label, &mut haystack);
                        if let Some(score) = pattern.score(hay, &mut matcher) {
                            scored.push((preset, score));
                        }
                    }
                    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.id.cmp(b.0.id)));
                    self.theme_matches = scored.into_iter().map(|(p, _)| p).collect();
                }
            }
            PaletteMode::WorkspaceSymbols => {
                let query = self.query.trim();
                if query.is_empty() {
                    self.workspace_symbol_matches = (0..self.workspace_symbols.len()).collect();
                } else {
                    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
                    let mut matcher = Matcher::new(Config::DEFAULT);
                    let mut haystack = Vec::new();
                    let mut scored: Vec<(usize, u32)> = Vec::new();
                    for (idx, sym) in self.workspace_symbols.iter().enumerate() {
                        let label = match &sym.container_name {
                            Some(c) if !c.is_empty() => format!("{c}::{}", sym.name),
                            _ => sym.name.clone(),
                        };
                        let hay = Utf32Str::new(&label, &mut haystack);
                        if let Some(score) = pattern.score(hay, &mut matcher) {
                            scored.push((idx, score));
                        }
                    }
                    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    self.workspace_symbol_matches =
                        scored.into_iter().map(|(idx, _)| idx).collect();
                }
            }
            PaletteMode::RecentWorkspaces => {}
        }
        self.selected = 0;
        self.scroll_offset = 0;
    }

    fn ensure_selected_in_view(&mut self, limit: usize) {
        let limit = limit.max(1);
        let count = self.match_count();
        if count == 0 {
            self.selected = 0;
            self.scroll_offset = 0;
            return;
        }
        if self.selected >= count {
            self.selected = count - 1;
        }
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset + limit {
            self.scroll_offset = self.selected + 1 - limit;
        }
    }

    fn window_range(&self, count: usize, max_rows: usize) -> (usize, usize) {
        let limit = max_rows.clamp(1, MAX_PALETTE_RESULTS);
        let start = self.effective_scroll_offset(count, limit);
        let end = (start + limit).min(count);
        (start, end)
    }

    fn effective_scroll_offset(&self, count: usize, limit: usize) -> usize {
        let limit = limit.max(1);
        let mut start = self.scroll_offset.min(count.saturating_sub(1));
        if self.selected < start {
            start = self.selected;
        } else if self.selected >= start + limit {
            start = self.selected + 1 - limit;
        }
        start
    }
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;

    #[test]
    fn close_clears_match_vectors() {
        let mut p = PaletteState::new();
        p.symbol_matches = vec![0, 1, 2];
        p.theme_matches = list_theme_presets().iter().collect();
        p.open = true;
        p.close();
        assert!(!p.open);
        assert!(p.symbol_matches.is_empty());
        assert!(p.theme_matches.is_empty());
        assert!(p.file_matches.is_empty());
        assert!(p.command_matches.is_empty());
    }

    #[test]
    fn themes_mode_preview_commit_revert() {
        let mut index = WorkspaceIndex::new(PathBuf::from("."));
        let mut p = PaletteState::new();
        p.open(PaletteMode::Themes, &mut index);
        assert_eq!(p.theme_matches().len(), 17);
        assert_eq!(p.selected_theme().unwrap().id, "lumen-amber");

        let act = p.handle_move_down();
        assert_eq!(act, PaletteAction::PreviewTheme("lumen-slate"));

        let act = p.handle_escape();
        assert_eq!(act, PaletteAction::RevertTheme);
        assert!(!p.is_open());

        p.open(PaletteMode::Themes, &mut index);
        p.handle_move_down();
        let act = p.handle_enter();
        assert_eq!(act, PaletteAction::CommitTheme("lumen-slate"));
        assert!(!p.is_open());
    }
}
