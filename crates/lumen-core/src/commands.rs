use std::fmt;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    FileSave,
    FileNewTab,
    FileCloseTab,
    FileQuickOpen,
    EditUndo,
    EditRedo,
    EditSelectAll,
    EditFindInFile,
    SearchFindInProject,
    ViewToggleFileTree,
    ViewFocusFileTree,
    ViewRefreshFileTree,
    ViewToggleLineNumbers,
    ViewToggleStatusBar,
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
    LspFindReferences,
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
    GitRefreshDiff,
    GitToggleDiffMarkers,
    GitNextChange,
    GitPrevChange,
    ConfigOpen,
    ConfigReload,
    AppQuit,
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

const BUILTIN_COMMANDS: [CommandEntry; 52] = [
    CommandEntry {
        id: CommandId::FileSave,
        label: "File: Save",
        shortcut_hint: Some("Ctrl+S"),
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
        id: CommandId::ViewToggleStatusBar,
        label: "View: Toggle Status Bar",
        shortcut_hint: None,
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
        id: CommandId::LspFindReferences,
        label: "LSP: Find References",
        shortcut_hint: Some("Shift+F12"),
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
        id: CommandId::AppQuit,
        label: "App: Quit",
        shortcut_hint: Some("Ctrl+Q"),
    },
];

pub fn builtin_commands() -> &'static [CommandEntry] {
    &BUILTIN_COMMANDS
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
