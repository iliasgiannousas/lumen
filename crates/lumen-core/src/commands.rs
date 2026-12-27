use std::fmt;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    FileSave,
    FileSaveAs,
    FileOpenFolder,
    FileNewFolder,
    WorkspaceAddFolder,
    FileNewTab,
    FileCloseTab,
    FileQuickOpen,
    FileCopyPath,
    EditUndo,
    EditRedo,
    EditSelectAll,
    EditFindInFile,
    SearchFindInProject,
    ViewToggleFileTree,
    ViewFocusFileTree,
    ViewRefreshFileTree,
    ViewToggleLineNumbers,
    ViewToggleWordWrap,
    ViewToggleStatusBar,
    ViewToggleFullscreen,
    ViewZoomIn,
    ViewZoomOut,
    ViewResetFontSize,
    ViewSplitRight,
    ViewSplitDown,
    ViewFocusOtherPane,
    ViewCloseSplitPane,
    ViewSwitchSplitOrientation,
    LspToggle,
    LspRestart,
    LspStopAll,
    LspGoToDefinition,
    LspTriggerCompletion,
    LspShowHover,
    LspRenameSymbol,
    LspDocumentSymbols,
    LspCodeActions,
    LspFormatDocument,
    EditSelectNextOccurrence,
    EditSelectAllOccurrences,
    EditAddCursorAbove,
    EditAddCursorBelow,
    ConfigToggleFormatOnSave,
    NavigateBack,
    NavigateForward,
    NavigateGoToLine,
    SessionClear,
    TerminalToggle,
    TerminalRestart,
    TerminalClear,
    TerminalSplitRight,
    TerminalSplitDown,
    TerminalClosePane,
    TerminalFocusNextPane,
    TerminalFocusPrevPane,
    TerminalSetShellPath,
    TerminalResetShellPath,
    GitRefreshDiff,
    GitToggleDiffMarkers,
    GitNextChange,
    GitPrevChange,
    ConfigOpen,
    ConfigReload,
    ConfigOpenWorkspace,
    ConfigInitWorkspace,
    WorkspaceTrust,
    WorkspaceUntrust,
    ConfigOpenKeybindings,
    ConfigReloadKeybindings,
    ConfigShowKeybindingWarnings,
    ThemeSelectColorTheme,
    HelpShowKeybindings,
    AppQuit,
}

impl CommandId {
    pub const ALL: &'static [CommandId] = &[
        Self::FileSave,
        Self::FileSaveAs,
        Self::FileOpenFolder,
        Self::FileNewFolder,
        Self::WorkspaceAddFolder,
        Self::FileNewTab,
        Self::FileCloseTab,
        Self::FileQuickOpen,
        Self::FileCopyPath,
        Self::EditUndo,
        Self::EditRedo,
        Self::EditSelectAll,
        Self::EditFindInFile,
        Self::SearchFindInProject,
        Self::ViewToggleFileTree,
        Self::ViewFocusFileTree,
        Self::ViewRefreshFileTree,
        Self::ViewToggleLineNumbers,
        Self::ViewToggleWordWrap,
        Self::ViewToggleStatusBar,
        Self::ViewToggleFullscreen,
        Self::ViewZoomIn,
        Self::ViewZoomOut,
        Self::ViewResetFontSize,
        Self::ViewSplitRight,
        Self::ViewSplitDown,
        Self::ViewFocusOtherPane,
        Self::ViewCloseSplitPane,
        Self::ViewSwitchSplitOrientation,
        Self::LspToggle,
        Self::LspRestart,
        Self::LspStopAll,
        Self::LspGoToDefinition,
        Self::LspTriggerCompletion,
        Self::LspShowHover,
        Self::LspRenameSymbol,
        Self::LspDocumentSymbols,
        Self::LspCodeActions,
        Self::LspFormatDocument,
        Self::EditSelectNextOccurrence,
        Self::EditSelectAllOccurrences,
        Self::EditAddCursorAbove,
        Self::EditAddCursorBelow,
        Self::ConfigToggleFormatOnSave,
        Self::NavigateBack,
        Self::NavigateForward,
        Self::NavigateGoToLine,
        Self::SessionClear,
        Self::TerminalToggle,
        Self::TerminalRestart,
        Self::TerminalClear,
        Self::TerminalSplitRight,
        Self::TerminalSplitDown,
        Self::TerminalClosePane,
        Self::TerminalFocusNextPane,
        Self::TerminalFocusPrevPane,
        Self::TerminalSetShellPath,
        Self::TerminalResetShellPath,
        Self::GitRefreshDiff,
        Self::GitToggleDiffMarkers,
        Self::GitNextChange,
        Self::GitPrevChange,
        Self::ConfigOpen,
        Self::ConfigReload,
        Self::ConfigOpenWorkspace,
        Self::ConfigInitWorkspace,
        Self::WorkspaceTrust,
        Self::WorkspaceUntrust,
        Self::ConfigOpenKeybindings,
        Self::ConfigReloadKeybindings,
        Self::ConfigShowKeybindingWarnings,
        Self::ThemeSelectColorTheme,
        Self::HelpShowKeybindings,
        Self::AppQuit,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FileSave => "file.save",
            Self::FileSaveAs => "file.save_as",
            Self::FileOpenFolder => "file.open_folder",
            Self::FileNewFolder => "file.new_folder",
            Self::WorkspaceAddFolder => "workspace.add_folder",
            Self::FileNewTab => "file.new_tab",
            Self::FileCloseTab => "file.close_tab",
            Self::FileQuickOpen => "file.quick_open",
            Self::FileCopyPath => "file.copy_path",
            Self::EditUndo => "edit.undo",
            Self::EditRedo => "edit.redo",
            Self::EditSelectAll => "edit.select_all",
            Self::EditFindInFile => "edit.find_in_file",
            Self::EditSelectNextOccurrence => "edit.select_next_occurrence",
            Self::EditSelectAllOccurrences => "edit.select_all_occurrences",
            Self::EditAddCursorAbove => "edit.add_cursor_above",
            Self::EditAddCursorBelow => "edit.add_cursor_below",
            Self::SearchFindInProject => "search.find_in_project",
            Self::ViewToggleFileTree => "view.toggle_sidebar",
            Self::ViewFocusFileTree => "view.focus_sidebar",
            Self::ViewRefreshFileTree => "view.refresh_sidebar",
            Self::ViewToggleLineNumbers => "view.toggle_line_numbers",
            Self::ViewToggleWordWrap => "view.toggle_word_wrap",
            Self::ViewToggleStatusBar => "view.toggle_status_bar",
            Self::ViewToggleFullscreen => "view.toggle_fullscreen",
            Self::ViewZoomIn => "view.zoom_in",
            Self::ViewZoomOut => "view.zoom_out",
            Self::ViewResetFontSize => "view.reset_font_size",
            Self::ViewSplitRight => "view.split_right",
            Self::ViewSplitDown => "view.split_down",
            Self::ViewFocusOtherPane => "view.focus_other_pane",
            Self::ViewCloseSplitPane => "view.close_split_pane",
            Self::ViewSwitchSplitOrientation => "view.switch_split_orientation",
            Self::LspToggle => "lsp.toggle_server",
            Self::LspRestart => "lsp.restart_server",
            Self::LspStopAll => "lsp.stop_all",
            Self::LspGoToDefinition => "lsp.go_to_definition",
            Self::LspTriggerCompletion => "lsp.trigger_completion",
            Self::LspShowHover => "lsp.show_hover",
            Self::LspRenameSymbol => "lsp.rename_symbol",
            Self::LspDocumentSymbols => "lsp.document_symbols",
            Self::LspCodeActions => "lsp.code_actions",
            Self::LspFormatDocument => "lsp.format_document",
            Self::NavigateBack => "navigate.back",
            Self::NavigateForward => "navigate.forward",
            Self::NavigateGoToLine => "navigate.go_to_line",
            Self::SessionClear => "session.clear",
            Self::TerminalToggle => "terminal.toggle",
            Self::TerminalRestart => "terminal.restart",
            Self::TerminalClear => "terminal.clear",
            Self::TerminalSplitRight => "terminal.split_right",
            Self::TerminalSplitDown => "terminal.split_down",
            Self::TerminalClosePane => "terminal.close_pane",
            Self::TerminalFocusNextPane => "terminal.focus_next_pane",
            Self::TerminalFocusPrevPane => "terminal.focus_prev_pane",
            Self::TerminalSetShellPath => "terminal.set_shell_path",
            Self::TerminalResetShellPath => "terminal.reset_shell_path",
            Self::GitRefreshDiff => "git.refresh_diff",
            Self::GitToggleDiffMarkers => "git.toggle_diff_markers",
            Self::GitNextChange => "git.next_change",
            Self::GitPrevChange => "git.prev_change",
            Self::ConfigOpen => "config.open",
            Self::ConfigReload => "config.reload",
            Self::ConfigOpenWorkspace => "config.open_workspace",
            Self::ConfigInitWorkspace => "config.init_workspace",
            Self::WorkspaceTrust => "workspace.trust",
            Self::WorkspaceUntrust => "workspace.untrust",
            Self::ConfigToggleFormatOnSave => "config.toggle_format_on_save",
            Self::ConfigOpenKeybindings => "config.open_keybindings",
            Self::ConfigReloadKeybindings => "config.reload_keybindings",
            Self::ConfigShowKeybindingWarnings => "config.show_keybinding_warnings",
            Self::ThemeSelectColorTheme => "theme.select_color_theme",
            Self::HelpShowKeybindings => "help.show_keybindings",
            Self::AppQuit => "app.quit",
        }
    }

    pub fn from_id_str(s: &str) -> Option<CommandId> {
        let normalized = s.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "file.save" => Some(Self::FileSave),
            "file.save_as" => Some(Self::FileSaveAs),
            "file.open_folder" => Some(Self::FileOpenFolder),
            "file.new_folder" => Some(Self::FileNewFolder),
            "workspace.add_folder" => Some(Self::WorkspaceAddFolder),
            "file.new_tab" => Some(Self::FileNewTab),
            "file.close_tab" => Some(Self::FileCloseTab),
            "file.quick_open" => Some(Self::FileQuickOpen),
            "file.copy_path" => Some(Self::FileCopyPath),
            "edit.undo" => Some(Self::EditUndo),
            "edit.redo" => Some(Self::EditRedo),
            "edit.select_all" => Some(Self::EditSelectAll),
            "edit.find_in_file" => Some(Self::EditFindInFile),
            "edit.select_next_occurrence" => Some(Self::EditSelectNextOccurrence),
            "edit.select_all_occurrences" => Some(Self::EditSelectAllOccurrences),
            "edit.add_cursor_above" => Some(Self::EditAddCursorAbove),
            "edit.add_cursor_below" => Some(Self::EditAddCursorBelow),
            "search.find_in_project" => Some(Self::SearchFindInProject),
            "view.toggle_sidebar" => Some(Self::ViewToggleFileTree),
            "view.focus_sidebar" => Some(Self::ViewFocusFileTree),
            "view.refresh_sidebar" => Some(Self::ViewRefreshFileTree),
            "view.toggle_line_numbers" => Some(Self::ViewToggleLineNumbers),
            "view.toggle_word_wrap" => Some(Self::ViewToggleWordWrap),
            "view.toggle_status_bar" => Some(Self::ViewToggleStatusBar),
            "view.toggle_fullscreen" => Some(Self::ViewToggleFullscreen),
            "view.zoom_in" => Some(Self::ViewZoomIn),
            "view.zoom_out" => Some(Self::ViewZoomOut),
            "view.reset_font_size" => Some(Self::ViewResetFontSize),
            "view.split_right" => Some(Self::ViewSplitRight),
            "view.split_down" => Some(Self::ViewSplitDown),
            "view.focus_other_pane" => Some(Self::ViewFocusOtherPane),
            "view.close_split_pane" => Some(Self::ViewCloseSplitPane),
            "view.switch_split_orientation" => Some(Self::ViewSwitchSplitOrientation),
            "lsp.toggle_server" => Some(Self::LspToggle),
            "lsp.restart_server" => Some(Self::LspRestart),
            "lsp.stop_all" => Some(Self::LspStopAll),
            "lsp.go_to_definition" => Some(Self::LspGoToDefinition),
            "lsp.trigger_completion" => Some(Self::LspTriggerCompletion),
            "lsp.show_hover" => Some(Self::LspShowHover),
            "lsp.rename_symbol" => Some(Self::LspRenameSymbol),
            "lsp.document_symbols" => Some(Self::LspDocumentSymbols),
            "lsp.code_actions" => Some(Self::LspCodeActions),
            "lsp.format_document" => Some(Self::LspFormatDocument),
            "navigate.back" => Some(Self::NavigateBack),
            "navigate.forward" => Some(Self::NavigateForward),
            "navigate.go_to_line" => Some(Self::NavigateGoToLine),
            "session.clear" => Some(Self::SessionClear),
            "terminal.toggle" => Some(Self::TerminalToggle),
            "terminal.restart" => Some(Self::TerminalRestart),
            "terminal.clear" => Some(Self::TerminalClear),
            "terminal.split_right" => Some(Self::TerminalSplitRight),
            "terminal.split_down" => Some(Self::TerminalSplitDown),
            "terminal.close_pane" => Some(Self::TerminalClosePane),
            "terminal.focus_next_pane" => Some(Self::TerminalFocusNextPane),
            "terminal.focus_prev_pane" => Some(Self::TerminalFocusPrevPane),
            "terminal.set_shell_path" => Some(Self::TerminalSetShellPath),
            "terminal.reset_shell_path" => Some(Self::TerminalResetShellPath),
            "git.refresh_diff" => Some(Self::GitRefreshDiff),
            "git.toggle_diff_markers" => Some(Self::GitToggleDiffMarkers),
            "git.next_change" => Some(Self::GitNextChange),
            "git.prev_change" => Some(Self::GitPrevChange),
            "config.open" => Some(Self::ConfigOpen),
            "config.reload" => Some(Self::ConfigReload),
            "config.open_workspace" => Some(Self::ConfigOpenWorkspace),
            "config.init_workspace" => Some(Self::ConfigInitWorkspace),
            "workspace.trust" => Some(Self::WorkspaceTrust),
            "workspace.untrust" => Some(Self::WorkspaceUntrust),
            "config.toggle_format_on_save" => Some(Self::ConfigToggleFormatOnSave),
            "config.open_keybindings" => Some(Self::ConfigOpenKeybindings),
            "config.reload_keybindings" => Some(Self::ConfigReloadKeybindings),
            "config.show_keybinding_warnings" => Some(Self::ConfigShowKeybindingWarnings),
            "theme.select_color_theme" => Some(Self::ThemeSelectColorTheme),
            "help.show_keybindings" => Some(Self::HelpShowKeybindings),
            "app.quit" => Some(Self::AppQuit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandEntry {
    pub id: CommandId,
    pub label: &'static str,
    pub shortcut_hint: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandMatch {
    pub entry: CommandEntry,
    pub score: u32,
}

const BUILTIN_COMMANDS: [CommandEntry; 74] = [
    CommandEntry {
        id: CommandId::FileSave,
        label: "File: Save",
        shortcut_hint: Some("Ctrl+S"),
    },
    CommandEntry {
        id: CommandId::FileSaveAs,
        label: "File: Save As...",
        shortcut_hint: Some("Ctrl+Shift+S"),
    },
    CommandEntry {
        id: CommandId::FileOpenFolder,
        label: "File: Open Folder...",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::FileNewFolder,
        label: "File: New Folder...",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::WorkspaceAddFolder,
        label: "Workspace: Add Folder to Workspace...",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::FileNewTab,
        label: "File: New Tab",
        shortcut_hint: Some("Ctrl+N"),
    },
    CommandEntry {
        id: CommandId::FileCloseTab,
        label: "File: Close Tab",
        shortcut_hint: Some("Ctrl+W"),
    },
    CommandEntry {
        id: CommandId::FileQuickOpen,
        label: "File: Quick Open",
        shortcut_hint: Some("Ctrl+P"),
    },
    CommandEntry {
        id: CommandId::FileCopyPath,
        label: "File: Copy Full Path",
        shortcut_hint: Some("Ctrl+L"),
    },
    CommandEntry {
        id: CommandId::EditUndo,
        label: "Edit: Undo",
        shortcut_hint: Some("Ctrl+Z"),
    },
    CommandEntry {
        id: CommandId::EditRedo,
        label: "Edit: Redo",
        shortcut_hint: Some("Ctrl+Shift+Z"),
    },
    CommandEntry {
        id: CommandId::EditSelectAll,
        label: "Edit: Select All",
        shortcut_hint: Some("Ctrl+A"),
    },
    CommandEntry {
        id: CommandId::EditFindInFile,
        label: "Edit: Find in File",
        shortcut_hint: Some("Ctrl+F"),
    },
    CommandEntry {
        id: CommandId::SearchFindInProject,
        label: "Search: Find in Project",
        shortcut_hint: Some("Ctrl+Shift+F"),
    },
    CommandEntry {
        id: CommandId::ViewToggleFileTree,
        label: "View: Toggle File Tree",
        shortcut_hint: Some("Ctrl+B"),
    },
    CommandEntry {
        id: CommandId::ViewFocusFileTree,
        label: "View: Focus File Tree",
        shortcut_hint: Some("Ctrl+Shift+E"),
    },
    CommandEntry {
        id: CommandId::ViewRefreshFileTree,
        label: "View: Refresh File Tree",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ViewToggleLineNumbers,
        label: "View: Toggle Line Numbers",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ViewToggleWordWrap,
        label: "View: Toggle Word Wrap",
        shortcut_hint: Some("Alt+Z"),
    },
    CommandEntry {
        id: CommandId::ViewToggleStatusBar,
        label: "View: Toggle Status Bar",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ViewToggleFullscreen,
        label: "View: Toggle Full Screen",
        shortcut_hint: Some("F11"),
    },
    CommandEntry {
        id: CommandId::ViewZoomIn,
        label: "View: Zoom In",
        shortcut_hint: Some("Ctrl+="),
    },
    CommandEntry {
        id: CommandId::ViewZoomOut,
        label: "View: Zoom Out",
        shortcut_hint: Some("Ctrl+-"),
    },
    CommandEntry {
        id: CommandId::ViewResetFontSize,
        label: "View: Reset Font Size",
        shortcut_hint: Some("Ctrl+0"),
    },
    CommandEntry {
        id: CommandId::ViewSplitRight,
        label: "View: Split Right (Vertical)",
        shortcut_hint: Some("Ctrl+\\"),
    },
    CommandEntry {
        id: CommandId::ViewSplitDown,
        label: "View: Split Down (Horizontal)",
        shortcut_hint: Some("Ctrl+Shift+\\"),
    },
    CommandEntry {
        id: CommandId::ViewFocusOtherPane,
        label: "View: Focus Other Pane",
        shortcut_hint: Some("Ctrl+1 / Ctrl+2"),
    },
    CommandEntry {
        id: CommandId::ViewCloseSplitPane,
        label: "View: Close Split Pane",
        shortcut_hint: Some("Ctrl+Alt+W"),
    },
    CommandEntry {
        id: CommandId::ViewSwitchSplitOrientation,
        label: "View: Switch Split Orientation",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::LspToggle,
        label: "LSP: Toggle Server for Current Language",
        shortcut_hint: Some("Ctrl+Shift+L"),
    },
    CommandEntry {
        id: CommandId::LspRestart,
        label: "LSP: Restart Current Server",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::LspStopAll,
        label: "LSP: Stop All Servers",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::LspGoToDefinition,
        label: "LSP: Go to Definition",
        shortcut_hint: Some("F12"),
    },
    CommandEntry {
        id: CommandId::LspTriggerCompletion,
        label: "LSP: Trigger Completion",
        shortcut_hint: Some("Ctrl+Space"),
    },
    CommandEntry {
        id: CommandId::LspShowHover,
        label: "LSP: Show Hover Info",
        shortcut_hint: Some("Ctrl+K"),
    },
    CommandEntry {
        id: CommandId::LspRenameSymbol,
        label: "LSP: Rename Symbol",
        shortcut_hint: Some("F2"),
    },
    CommandEntry {
        id: CommandId::LspDocumentSymbols,
        label: "LSP: Go to Symbol in File...",
        shortcut_hint: Some("Ctrl+Shift+O"),
    },
    CommandEntry {
        id: CommandId::LspCodeActions,
        label: "LSP: Code Actions / Quick Fix",
        shortcut_hint: Some("Ctrl+."),
    },
    CommandEntry {
        id: CommandId::LspFormatDocument,
        label: "LSP: Format Document",
        shortcut_hint: Some("Shift+Alt+F"),
    },
    CommandEntry {
        id: CommandId::EditSelectNextOccurrence,
        label: "Edit: Add Cursor to Next Match",
        shortcut_hint: Some("Ctrl+D"),
    },
    CommandEntry {
        id: CommandId::EditSelectAllOccurrences,
        label: "Edit: Select All Occurrences",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::EditAddCursorAbove,
        label: "Edit: Add Cursor Above",
        shortcut_hint: Some("Ctrl+Alt+Up"),
    },
    CommandEntry {
        id: CommandId::EditAddCursorBelow,
        label: "Edit: Add Cursor Below",
        shortcut_hint: Some("Ctrl+Alt+Down"),
    },
    CommandEntry {
        id: CommandId::ConfigToggleFormatOnSave,
        label: "Config: Toggle Format on Save",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::NavigateBack,
        label: "Navigate: Go Back",
        shortcut_hint: Some("Alt+Left"),
    },
    CommandEntry {
        id: CommandId::NavigateForward,
        label: "Navigate: Go Forward",
        shortcut_hint: Some("Alt+Right"),
    },
    CommandEntry {
        id: CommandId::NavigateGoToLine,
        label: "Navigate: Go to Line...",
        shortcut_hint: Some("Ctrl+G"),
    },
    CommandEntry {
        id: CommandId::SessionClear,
        label: "Session: Clear Saved Session",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::TerminalToggle,
        label: "Terminal: Toggle Panel",
        shortcut_hint: Some("Ctrl+`"),
    },
    CommandEntry {
        id: CommandId::TerminalRestart,
        label: "Terminal: Restart Shell",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::TerminalClear,
        label: "Terminal: Clear Scrollback",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::TerminalSplitRight,
        label: "Terminal: Split Right",
        shortcut_hint: Some("Ctrl+Shift+R"),
    },
    CommandEntry {
        id: CommandId::TerminalSplitDown,
        label: "Terminal: Split Down",
        shortcut_hint: Some("Ctrl+Shift+D"),
    },
    CommandEntry {
        id: CommandId::TerminalClosePane,
        label: "Terminal: Close Pane",
        shortcut_hint: Some("Ctrl+Shift+W"),
    },
    CommandEntry {
        id: CommandId::TerminalFocusNextPane,
        label: "Terminal: Focus Next Pane",
        shortcut_hint: Some("Ctrl+Shift+]"),
    },
    CommandEntry {
        id: CommandId::TerminalFocusPrevPane,
        label: "Terminal: Focus Previous Pane",
        shortcut_hint: Some("Ctrl+Shift+["),
    },
    CommandEntry {
        id: CommandId::TerminalSetShellPath,
        label: "Terminal: Configure Shell Path...",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::TerminalResetShellPath,
        label: "Terminal: Reset Shell to System Default",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::GitRefreshDiff,
        label: "Git: Refresh Diff Markers",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::GitToggleDiffMarkers,
        label: "Git: Toggle Gutter Diff Markers",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::GitNextChange,
        label: "Git: Next Change",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::GitPrevChange,
        label: "Git: Previous Change",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigOpen,
        label: "Config: Open config.toml",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigReload,
        label: "Config: Reload config.toml",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigOpenWorkspace,
        label: "Config: Open Workspace .lumen/config.toml",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigInitWorkspace,
        label: "Config: Initialize Workspace .lumen/config.toml",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::WorkspaceTrust,
        label: "Workspace: Trust Current Workspace",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::WorkspaceUntrust,
        label: "Workspace: Untrust Current Workspace",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigOpenKeybindings,
        label: "Config: Open keybindings.toml",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigReloadKeybindings,
        label: "Config: Reload keybindings.toml",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ConfigShowKeybindingWarnings,
        label: "Config: Show Keybinding Warnings",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::ThemeSelectColorTheme,
        label: "Theme: Select Color Theme...",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::HelpShowKeybindings,
        label: "Help: Show Keybindings Cheatsheet",
        shortcut_hint: None,
    },
    CommandEntry {
        id: CommandId::AppQuit,
        label: "App: Quit",
        shortcut_hint: Some("Ctrl+Q"),
    },
];

pub fn builtin_commands() -> &'static [CommandEntry] {
    &BUILTIN_COMMANDS
}

pub fn all_command_ids() -> &'static [CommandId] {
    CommandId::ALL
}

pub fn command_entry(id: CommandId) -> Option<CommandEntry> {
    BUILTIN_COMMANDS
        .iter()
        .copied()
        .find(|entry| entry.id == id)
}

pub struct CommandMatcher {
    matcher: Matcher,
    haystack_buf: Vec<char>,
}

impl Default for CommandMatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for CommandMatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandMatcher").finish()
    }
}

impl CommandMatcher {
    pub fn new() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            haystack_buf: Vec::new(),
        }
    }

    pub fn search(&mut self, query: &str) -> Vec<CommandMatch> {
        let commands = builtin_commands();
        if query.trim().is_empty() {
            return commands
                .iter()
                .copied()
                .map(|entry| CommandMatch { entry, score: 0 })
                .collect();
        }

        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut scored: Vec<(usize, CommandMatch)> = Vec::new();

        for (idx, &entry) in commands.iter().enumerate() {
            let haystack = Utf32Str::new(entry.label, &mut self.haystack_buf);
            if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                scored.push((idx, CommandMatch { entry, score }));
            }
        }

        scored.sort_by(|(idx_a, a), (idx_b, b)| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.entry.label.len().cmp(&b.entry.label.len()))
                .then_with(|| idx_a.cmp(idx_b))
        });

        scored.into_iter().map(|(_, m)| m).collect()
    }
}
