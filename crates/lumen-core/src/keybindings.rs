use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::commands::CommandId;
use crate::config::{resolve_config_path_with_env, write_atomic};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyContext {
    Global,
    Editor,
    Sidebar,
    Terminal,
    Palette,
    Search,
}

impl KeyContext {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "global" => Some(Self::Global),
            "editor" => Some(Self::Editor),
            "sidebar" => Some(Self::Sidebar),
            "terminal" => Some(Self::Terminal),
            "palette" => Some(Self::Palette),
            "search" => Some(Self::Search),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Editor => "editor",
            Self::Sidebar => "sidebar",
            Self::Terminal => "terminal",
            Self::Palette => "palette",
            Self::Search => "search",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyToken {
    Char(char),
    Space,
    Enter,
    Tab,
    Backspace,
    Delete,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
}

impl KeyToken {
    fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("missing key token".to_string());
        }
        let lower = trimmed.to_ascii_lowercase();
        let token = match lower.as_str() {
            "backquote" | "grave" | "backtick" | "`" => Self::Char('`'),
            "backslash" | "\\" => Self::Char('\\'),
            "slash" | "/" => Self::Char('/'),
            "comma" | "," => Self::Char(','),
            "period" | "dot" | "." => Self::Char('.'),
            "plus" | "equal" | "equals" | "=" | "+" => Self::Char('='),
            "minus" | "hyphen" | "-" => Self::Char('-'),
            "esc" | "escape" => Self::Escape,
            "up" | "arrowup" => Self::Up,
            "down" | "arrowdown" => Self::Down,
            "left" | "arrowleft" => Self::Left,
            "right" | "arrowright" => Self::Right,
            "space" | "spacebar" => Self::Space,
            "enter" | "return" => Self::Enter,
            "tab" => Self::Tab,
            "backspace" | "bs" => Self::Backspace,
            "delete" | "del" => Self::Delete,
            "home" => Self::Home,
            "end" => Self::End,
            "pageup" | "pgup" => Self::PageUp,
            "pagedown" | "pgdn" => Self::PageDown,
            _ if lower.starts_with('f') && lower.len() >= 2 => {
                if let Ok(n) = lower[1..].parse::<u8>()
                    && (1..=12).contains(&n)
                {
                    return Ok(Self::F(n));
                }
                return Err(format!("unknown key token '{trimmed}'"));
            }
            _ => {
                let mut chars = lower.chars();
                let Some(ch) = chars.next() else {
                    return Err("missing key token".to_string());
                };
                if chars.next().is_some() {
                    return Err(format!("unknown key token '{trimmed}'"));
                }
                if ch.is_ascii_lowercase()
                    || ch.is_ascii_digit()
                    || matches!(
                        ch,
                        '`' | '\\' | '.' | '=' | '-' | '/' | ',' | ';' | '\'' | '[' | ']'
                    )
                {
                    Self::Char(ch)
                } else {
                    return Err(format!("unsupported key character '{trimmed}'"));
                }
            }
        };
        Ok(token)
    }
}

impl fmt::Display for KeyToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Char(ch) if ch.is_ascii_lowercase() => write!(f, "{}", ch.to_ascii_uppercase()),
            Self::Char(ch) => write!(f, "{ch}"),
            Self::Space => write!(f, "Space"),
            Self::Enter => write!(f, "Enter"),
            Self::Tab => write!(f, "Tab"),
            Self::Backspace => write!(f, "Backspace"),
            Self::Delete => write!(f, "Delete"),
            Self::Escape => write!(f, "Escape"),
            Self::Up => write!(f, "Up"),
            Self::Down => write!(f, "Down"),
            Self::Left => write!(f, "Left"),
            Self::Right => write!(f, "Right"),
            Self::Home => write!(f, "Home"),
            Self::End => write!(f, "End"),
            Self::PageUp => write!(f, "PageUp"),
            Self::PageDown => write!(f, "PageDown"),
            Self::F(n) => write!(f, "F{n}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
    pub key: KeyToken,
}

impl KeyChord {
    pub const fn new(ctrl: bool, shift: bool, alt: bool, super_key: bool, key: KeyToken) -> Self {
        Self {
            ctrl,
            shift,
            alt,
            super_key,
            key,
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("empty key chord".to_string());
        }

        // Handle trailing '+' key such as "Ctrl++" or "+"
        let (mod_source, trailing_plus_key) = if trimmed == "+" {
            ("", true)
        } else if let Some(prefix) = trimmed.strip_suffix("++") {
            (prefix, true)
        } else {
            (trimmed, false)
        };

        let mut parts: Vec<&str> = if mod_source.is_empty() {
            Vec::new()
        } else {
            mod_source.split('+').map(str::trim).collect()
        };

        if parts.iter().any(|p| p.is_empty()) {
            return Err(format!("invalid key chord '{trimmed}'"));
        }

        let key_part = if trailing_plus_key {
            "+"
        } else {
            parts
                .pop()
                .ok_or_else(|| format!("missing key token in '{trimmed}'"))?
        };

        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        let mut super_key = false;

        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" | "option" => alt = true,
                "super" | "meta" | "cmd" | "command" => super_key = true,
                other => return Err(format!("unknown modifier '{other}' in '{trimmed}'")),
            }
        }

        let key = KeyToken::parse(key_part)?;
        Ok(Self {
            ctrl,
            shift,
            alt,
            super_key,
            key,
        })
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            write!(f, "Ctrl+")?;
        }
        if self.shift {
            write!(f, "Shift+")?;
        }
        if self.alt {
            write!(f, "Alt+")?;
        }
        if self.super_key {
            write!(f, "Super+")?;
        }
        write!(f, "{}", self.key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingEntry {
    pub key: String,
    pub command: String,
    #[serde(default)]
    pub when: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct KeybindingsFile {
    #[serde(default)]
    pub bindings: Vec<BindingEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapWarning {
    pub entry_index: Option<usize>,
    pub message: String,
}

impl fmt::Display for KeymapWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(idx) = self.entry_index {
            write!(f, "bindings[{idx}]: {}", self.message)
        } else {
            write!(f, "{}", self.message)
        }
    }
}

#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: HashMap<(KeyChord, KeyContext), CommandId>,
    hints: HashMap<CommandId, String>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::default_keymap()
    }
}

impl Keymap {
    pub fn default_context_for(cmd: CommandId) -> KeyContext {
        match cmd {
            CommandId::FileCopyPath
            | CommandId::EditUndo
            | CommandId::EditRedo
            | CommandId::EditSelectAll
            | CommandId::EditFindInFile
            | CommandId::EditReplaceInFile
            | CommandId::EditFindNext
            | CommandId::EditFindPrev
            | CommandId::EditSelectNextOccurrence
            | CommandId::EditSelectAllOccurrences
            | CommandId::EditAddCursorAbove
            | CommandId::EditAddCursorBelow
            | CommandId::EditMoveWordLeft
            | CommandId::EditMoveWordRight
            | CommandId::EditSelectWordLeft
            | CommandId::EditSelectWordRight
            | CommandId::EditDeleteWordLeft
            | CommandId::EditDeleteWordRight
            | CommandId::EditToggleLineComment
            | CommandId::EditToggleBlockComment
            | CommandId::EditMoveLineUp
            | CommandId::EditMoveLineDown
            | CommandId::EditDuplicateLine
            | CommandId::EditDeleteLine
            | CommandId::EditJoinLines
            | CommandId::EditSortLinesAsc
            | CommandId::EditSortLinesDesc
            | CommandId::EditTransformUppercase
            | CommandId::EditTransformLowercase
            | CommandId::EditTransformTitlecase
            | CommandId::EditTransformSnakeCase
            | CommandId::EditTransformCamelCase
            | CommandId::EditIndentLine
            | CommandId::EditOutdentLine
            | CommandId::NavigateJumpToMatchingBracket
            | CommandId::EditToggleFold
            | CommandId::EditFoldAll
            | CommandId::EditUnfoldAll
            | CommandId::EditInsertSnippet
            | CommandId::EditToggleBookmark
            | CommandId::NavigateNextBookmark
            | CommandId::NavigatePrevBookmark
            | CommandId::LspGoToDefinition
            | CommandId::LspRenameSymbol
            | CommandId::LspCodeActions
            | CommandId::LspFormatDocument
            | CommandId::LspTriggerCompletion
            | CommandId::LspShowHover
            | CommandId::LspFindReferences
            | CommandId::LspGoToImplementation
            | CommandId::LspGoToTypeDefinition
            | CommandId::LspSignatureHelp
            | CommandId::LspPeekDefinition
            | CommandId::LspCallHierarchy
            | CommandId::LspTypeHierarchy
            | CommandId::LspFormatSelection
            | CommandId::LspOrganizeImports
            | CommandId::GitNextChange
            | CommandId::GitPrevChange
            | CommandId::GitStageHunk
            | CommandId::GitUnstageHunk
            | CommandId::GitDiscardHunk
            | CommandId::GitPreviewHunkDiff
            | CommandId::GitAcceptConflictCurrent
            | CommandId::GitAcceptConflictIncoming
            | CommandId::GitAcceptConflictBoth
            | CommandId::GitNextConflict
            | CommandId::GitPrevConflict => KeyContext::Editor,
            CommandId::FileNewFile
            | CommandId::FileRenameInTree
            | CommandId::FileDeleteInTree
            | CommandId::FileDuplicateInTree
            | CommandId::FileRevealInFileManager
            | CommandId::ViewFilterFileTree => KeyContext::Sidebar,
            CommandId::TerminalClear
            | CommandId::TerminalRestart
            | CommandId::TerminalSplitRight
            | CommandId::TerminalSplitDown
            | CommandId::TerminalClosePane
            | CommandId::TerminalFocusNextPane
            | CommandId::TerminalFocusPrevPane => KeyContext::Terminal,
            _ => KeyContext::Global,
        }
    }

    pub fn default_keymap() -> Self {
        let defaults: &[(KeyChord, KeyContext, CommandId)] = &[
            // Global
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('s')),
                KeyContext::Global,
                CommandId::FileSave,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('n')),
                KeyContext::Global,
                CommandId::FileNewTab,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('w')),
                KeyContext::Global,
                CommandId::FileCloseTab,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('p')),
                KeyContext::Global,
                CommandId::FileQuickOpen,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('q')),
                KeyContext::Global,
                CommandId::AppQuit,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('b')),
                KeyContext::Global,
                CommandId::ViewToggleFileTree,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('e')),
                KeyContext::Global,
                CommandId::ViewFocusFileTree,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::Char('z')),
                KeyContext::Editor,
                CommandId::ViewToggleWordWrap,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('=')),
                KeyContext::Global,
                CommandId::ViewZoomIn,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('-')),
                KeyContext::Global,
                CommandId::ViewZoomOut,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('0')),
                KeyContext::Global,
                CommandId::ViewResetFontSize,
            ),
            (
                KeyChord::new(false, false, false, false, KeyToken::F(11)),
                KeyContext::Global,
                CommandId::ViewToggleFullscreen,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('\\')),
                KeyContext::Global,
                CommandId::ViewSplitRight,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('\\')),
                KeyContext::Global,
                CommandId::ViewSplitDown,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Char('w')),
                KeyContext::Global,
                CommandId::ViewCloseSplitPane,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('w')),
                KeyContext::Global,
                CommandId::ViewCloseSplitPane,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('f')),
                KeyContext::Global,
                CommandId::SearchFindInProject,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('l')),
                KeyContext::Global,
                CommandId::LspToggle,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('o')),
                KeyContext::Global,
                CommandId::LspDocumentSymbols,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('g')),
                KeyContext::Global,
                CommandId::NavigateGoToLine,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('`')),
                KeyContext::Global,
                CommandId::TerminalToggle,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::Left),
                KeyContext::Global,
                CommandId::NavigateBack,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::Right),
                KeyContext::Global,
                CommandId::NavigateForward,
            ),
            // Editor-scoped
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('l')),
                KeyContext::Editor,
                CommandId::FileCopyPath,
            ),
            // Sidebar-scoped
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('l')),
                KeyContext::Sidebar,
                CommandId::FileCopyPath,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('z')),
                KeyContext::Editor,
                CommandId::EditUndo,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('z')),
                KeyContext::Editor,
                CommandId::EditRedo,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('y')),
                KeyContext::Editor,
                CommandId::EditRedo,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('a')),
                KeyContext::Editor,
                CommandId::EditSelectAll,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('f')),
                KeyContext::Editor,
                CommandId::EditFindInFile,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('d')),
                KeyContext::Editor,
                CommandId::EditSelectNextOccurrence,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Up),
                KeyContext::Editor,
                CommandId::EditAddCursorAbove,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Down),
                KeyContext::Editor,
                CommandId::EditAddCursorBelow,
            ),
            (
                KeyChord::new(false, false, false, false, KeyToken::F(12)),
                KeyContext::Editor,
                CommandId::LspGoToDefinition,
            ),
            (
                KeyChord::new(false, false, false, false, KeyToken::F(2)),
                KeyContext::Editor,
                CommandId::LspRenameSymbol,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('.')),
                KeyContext::Editor,
                CommandId::LspCodeActions,
            ),
            (
                KeyChord::new(false, true, true, false, KeyToken::Char('f')),
                KeyContext::Editor,
                CommandId::LspFormatDocument,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Space),
                KeyContext::Editor,
                CommandId::LspTriggerCompletion,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('k')),
                KeyContext::Editor,
                CommandId::LspShowHover,
            ),
            // Terminal-scoped (Tern controls)
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('r')),
                KeyContext::Terminal,
                CommandId::TerminalSplitRight,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('d')),
                KeyContext::Terminal,
                CommandId::TerminalSplitDown,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('w')),
                KeyContext::Terminal,
                CommandId::TerminalClosePane,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char(']')),
                KeyContext::Terminal,
                CommandId::TerminalFocusNextPane,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('[')),
                KeyContext::Terminal,
                CommandId::TerminalFocusPrevPane,
            ),
            // New Global bindings (Sections 1-5)
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('h')),
                KeyContext::Global,
                CommandId::SearchReplaceInProject,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('t')),
                KeyContext::Global,
                CommandId::LspWorkspaceSymbols,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('m')),
                KeyContext::Global,
                CommandId::ViewToggleProblemsPanel,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('u')),
                KeyContext::Global,
                CommandId::ViewFocusOutline,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('t')),
                KeyContext::Global,
                CommandId::FileReopenClosedTab,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Char('z')),
                KeyContext::Global,
                CommandId::ViewToggleZenMode,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('g')),
                KeyContext::Global,
                CommandId::ViewFocusSourceControl,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Char('r')),
                KeyContext::Global,
                CommandId::WorkspaceOpenRecent,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('n')),
                KeyContext::Global,
                CommandId::WindowNewWindow,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char(',')),
                KeyContext::Global,
                CommandId::ConfigOpenSettingsUi,
            ),
            // New Editor-scoped bindings (Sections 1-5)
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('h')),
                KeyContext::Editor,
                CommandId::EditReplaceInFile,
            ),
            (
                KeyChord::new(false, false, false, false, KeyToken::F(3)),
                KeyContext::Editor,
                CommandId::EditFindNext,
            ),
            (
                KeyChord::new(false, true, false, false, KeyToken::F(3)),
                KeyContext::Editor,
                CommandId::EditFindPrev,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Left),
                KeyContext::Editor,
                CommandId::EditMoveWordLeft,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Right),
                KeyContext::Editor,
                CommandId::EditMoveWordRight,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Left),
                KeyContext::Editor,
                CommandId::EditSelectWordLeft,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Right),
                KeyContext::Editor,
                CommandId::EditSelectWordRight,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Backspace),
                KeyContext::Editor,
                CommandId::EditDeleteWordLeft,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Delete),
                KeyContext::Editor,
                CommandId::EditDeleteWordRight,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('/')),
                KeyContext::Editor,
                CommandId::EditToggleLineComment,
            ),
            (
                KeyChord::new(false, true, true, false, KeyToken::Char('a')),
                KeyContext::Editor,
                CommandId::EditToggleBlockComment,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::Up),
                KeyContext::Editor,
                CommandId::EditMoveLineUp,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::Down),
                KeyContext::Editor,
                CommandId::EditMoveLineDown,
            ),
            (
                KeyChord::new(false, true, true, false, KeyToken::Down),
                KeyContext::Editor,
                CommandId::EditDuplicateLine,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('k')),
                KeyContext::Editor,
                CommandId::EditDeleteLine,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('j')),
                KeyContext::Editor,
                CommandId::EditJoinLines,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char(']')),
                KeyContext::Editor,
                CommandId::EditIndentLine,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::Char('[')),
                KeyContext::Editor,
                CommandId::EditOutdentLine,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Char('m')),
                KeyContext::Editor,
                CommandId::NavigateJumpToMatchingBracket,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char('[')),
                KeyContext::Editor,
                CommandId::EditToggleFold,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Char(']')),
                KeyContext::Editor,
                CommandId::EditUnfoldAll,
            ),
            (
                KeyChord::new(false, true, false, false, KeyToken::F(12)),
                KeyContext::Editor,
                CommandId::LspFindReferences,
            ),
            (
                KeyChord::new(true, false, false, false, KeyToken::F(12)),
                KeyContext::Editor,
                CommandId::LspGoToImplementation,
            ),
            (
                KeyChord::new(true, true, false, false, KeyToken::Space),
                KeyContext::Editor,
                CommandId::LspSignatureHelp,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::F(12)),
                KeyContext::Editor,
                CommandId::LspPeekDefinition,
            ),
            (
                KeyChord::new(false, true, true, false, KeyToken::Char('o')),
                KeyContext::Editor,
                CommandId::LspOrganizeImports,
            ),
            (
                KeyChord::new(true, false, true, false, KeyToken::Char('k')),
                KeyContext::Editor,
                CommandId::EditToggleBookmark,
            ),
            (
                KeyChord::new(false, false, true, false, KeyToken::F(3)),
                KeyContext::Editor,
                CommandId::GitPreviewHunkDiff,
            ),
            // New Sidebar-scoped bindings
            (
                KeyChord::new(false, false, false, false, KeyToken::F(2)),
                KeyContext::Sidebar,
                CommandId::FileRenameInTree,
            ),
            (
                KeyChord::new(false, false, false, false, KeyToken::Delete),
                KeyContext::Sidebar,
                CommandId::FileDeleteInTree,
            ),
        ];

        let mut bindings = HashMap::with_capacity(defaults.len());
        let mut hints = HashMap::with_capacity(defaults.len());
        for &(chord, ctx, cmd) in defaults {
            bindings.insert((chord, ctx), cmd);
            hints.entry(cmd).or_insert_with(|| chord.to_string());
        }

        Self { bindings, hints }
    }

    pub fn from_toml(toml_str: &str) -> (Self, Vec<KeymapWarning>) {
        let mut keymap = Self::default_keymap();
        let mut warnings = Vec::new();

        let file: KeybindingsFile = match toml::from_str(toml_str) {
            Ok(parsed) => parsed,
            Err(err) => {
                warnings.push(KeymapWarning {
                    entry_index: None,
                    message: format!("Invalid keybindings.toml: {err}"),
                });
                return (keymap, warnings);
            }
        };

        let mut user_overridden_cmds: std::collections::HashSet<(CommandId, KeyContext)> =
            std::collections::HashSet::new();

        for (idx, entry) in file.bindings.iter().enumerate() {
            let Some(cmd) = CommandId::from_id_str(&entry.command) else {
                warnings.push(KeymapWarning {
                    entry_index: Some(idx),
                    message: format!("Unknown command ID '{}'", entry.command.trim()),
                });
                continue;
            };

            let ctx = match entry.when.as_deref() {
                Some(raw_when) if !raw_when.trim().is_empty() => {
                    match KeyContext::parse(raw_when) {
                        Some(parsed) => parsed,
                        None => {
                            warnings.push(KeymapWarning {
                                entry_index: Some(idx),
                                message: format!(
                                    "Unknown context '{}' for command '{}'",
                                    raw_when.trim(),
                                    cmd.as_str()
                                ),
                            });
                            continue;
                        }
                    }
                }
                _ => Self::default_context_for(cmd),
            };

            let key_trimmed = entry.key.trim();
            if key_trimmed.is_empty() || key_trimmed.eq_ignore_ascii_case("none") {
                if entry.when.as_deref().is_some_and(|w| !w.trim().is_empty()) {
                    keymap
                        .bindings
                        .retain(|&(_, b_ctx), &mut b_cmd| !(b_cmd == cmd && b_ctx == ctx));
                } else {
                    keymap.bindings.retain(|_, &mut b_cmd| b_cmd != cmd);
                }
                keymap.hints.remove(&cmd);
                user_overridden_cmds.insert((cmd, ctx));
                continue;
            }

            let chord = match KeyChord::parse(key_trimmed) {
                Ok(parsed) => parsed,
                Err(err) => {
                    warnings.push(KeymapWarning {
                        entry_index: Some(idx),
                        message: format!("Invalid key '{}': {err}", entry.key),
                    });
                    continue;
                }
            };

            if is_bare_terminal_interrupt_or_eof(chord)
                && matches!(ctx, KeyContext::Terminal | KeyContext::Global)
            {
                let signal = if chord.key == KeyToken::Char('c') {
                    "SIGINT"
                } else {
                    "EOF"
                };
                warnings.push(KeymapWarning {
                    entry_index: Some(idx),
                    message: format!(
                        "Binding '{}' in '{}' context intercepts terminal {signal}",
                        chord,
                        ctx.as_str()
                    ),
                });
            }

            if let Some(&existing_cmd) = keymap.bindings.get(&(chord, ctx))
                && existing_cmd != cmd
            {
                warnings.push(KeymapWarning {
                    entry_index: Some(idx),
                    message: format!(
                        "Key '{}' in '{}' conflicts with '{}'; overriding with '{}'",
                        chord,
                        ctx.as_str(),
                        existing_cmd.as_str(),
                        cmd.as_str()
                    ),
                });
            }

            // First time the user rebinds a command in this context, replace its default binding(s)
            if user_overridden_cmds.insert((cmd, ctx)) {
                keymap
                    .bindings
                    .retain(|&(_, b_ctx), &mut b_cmd| !(b_cmd == cmd && b_ctx == ctx));
            }

            keymap.bindings.insert((chord, ctx), cmd);
            keymap.hints.insert(cmd, chord.to_string());
        }

        (keymap, warnings)
    }

    pub fn lookup(&self, chord: KeyChord, context: KeyContext) -> Option<CommandId> {
        if let Some(&cmd) = self.bindings.get(&(chord, context)) {
            return Some(cmd);
        }
        if context != KeyContext::Global {
            return self.bindings.get(&(chord, KeyContext::Global)).copied();
        }
        None
    }

    pub fn shortcut_hint_for(&self, cmd: CommandId) -> Option<String> {
        self.hints.get(&cmd).cloned()
    }
}

fn is_bare_terminal_interrupt_or_eof(chord: KeyChord) -> bool {
    chord.ctrl
        && !chord.shift
        && !chord.alt
        && !chord.super_key
        && matches!(chord.key, KeyToken::Char('c') | KeyToken::Char('d'))
}

pub fn resolve_keybindings_path_for_config(config_path: &Path) -> PathBuf {
    config_path.with_file_name("keybindings.toml")
}

pub fn resolve_keybindings_path_with_env(
    is_windows: bool,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    let cfg_path = resolve_config_path_with_env(is_windows, xdg_config_home, home, appdata)?;
    Some(resolve_keybindings_path_for_config(&cfg_path))
}

pub fn keybindings_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    let appdata = std::env::var_os("APPDATA");
    resolve_keybindings_path_with_env(
        cfg!(windows),
        xdg.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

pub fn load_keybindings() -> (Keymap, Vec<KeymapWarning>) {
    let Some(path) = keybindings_path() else {
        return (Keymap::default_keymap(), Vec::new());
    };
    load_keybindings_from_path(&path)
}

pub fn load_keybindings_from_path(path: &Path) -> (Keymap, Vec<KeymapWarning>) {
    let contents = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return (Keymap::default_keymap(), Vec::new());
        }
        Err(err) => {
            return (
                Keymap::default_keymap(),
                vec![KeymapWarning {
                    entry_index: None,
                    message: format!("Failed to read keybindings {}: {err}", path.display()),
                }],
            );
        }
    };
    Keymap::from_toml(&contents)
}

pub fn save_keybindings(toml_str: &str) -> io::Result<()> {
    let path = keybindings_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "could not resolve keybindings file path from environment",
        )
    })?;
    save_keybindings_to_path(&path, toml_str)
}

pub fn save_keybindings_to_path(path: &Path, toml_str: &str) -> io::Result<()> {
    write_atomic(path, toml_str.as_bytes())
}

pub fn default_keybindings_toml() -> &'static str {
    r#"# Lumen Keybindings Override File
# Saved changes reload automatically when editing this file in Lumen.
#
# Each [[bindings]] entry overrides or unbinds a command.
# Contexts ("when"): "global", "editor", "sidebar", "terminal", "palette", "search"
# Omit "when" to use the command's natural default context.
# Set key = "" or key = "None" to unbind a command.
#
# Examples:
# [[bindings]]
# key = "Ctrl+Alt+B"
# command = "view.toggle_sidebar"
#
# [[bindings]]
# key = "None"
# command = "file.new_tab"
#
# [[bindings]]
# key = "Ctrl+D"
# command = "edit.select_next_occurrence"
# when = "editor"
"#
}

pub fn ensure_default_keybindings_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    write_atomic(path, default_keybindings_toml().as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("lumen_kb_{prefix}_{pid}_{id}"));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn chord_parsing_aliases_and_canonical_display() {
        let p = KeyChord::parse("ctrl+shift+p").unwrap();
        assert_eq!(p.to_string(), "Ctrl+Shift+P");
        assert!(p.ctrl && p.shift && !p.alt && !p.super_key);

        assert_eq!(KeyChord::parse("Ctrl+`").unwrap().to_string(), "Ctrl+`");
        assert_eq!(
            KeyChord::parse("Control+Backquote").unwrap().to_string(),
            "Ctrl+`"
        );
        assert_eq!(
            KeyChord::parse("alt+arrowleft").unwrap().to_string(),
            "Alt+Left"
        );
        assert_eq!(
            KeyChord::parse("shift+f12").unwrap().to_string(),
            "Shift+F12"
        );
        assert_eq!(
            KeyChord::parse("Ctrl+Period").unwrap().to_string(),
            "Ctrl+."
        );
        assert_eq!(KeyChord::parse("Ctrl++").unwrap().to_string(), "Ctrl+=");
        assert_eq!(KeyChord::parse("Ctrl+Plus").unwrap().to_string(), "Ctrl+=");
        assert_eq!(KeyChord::parse("Ctrl+=").unwrap().to_string(), "Ctrl+=");
        assert_eq!(KeyChord::parse("Ctrl+Minus").unwrap().to_string(), "Ctrl+-");
        assert_eq!(
            KeyChord::parse("Meta+k").unwrap(),
            KeyChord::new(false, false, false, true, KeyToken::Char('k'))
        );
        assert_eq!(
            KeyChord::parse("Cmd+Option+Escape").unwrap().to_string(),
            "Alt+Super+Escape"
        );

        assert!(KeyChord::parse("").is_err());
        assert!(KeyChord::parse("Ctrl+").is_err());
        assert!(KeyChord::parse("SuperFoo+A").is_err());
        assert!(KeyChord::parse("Ctrl+F13").is_err());
    }

    #[test]
    fn default_keymap_contexts_keep_ctrl_d_out_of_terminal() {
        let km = Keymap::default_keymap();
        let ctrl_d = KeyChord::parse("Ctrl+D").unwrap();
        assert_eq!(
            km.lookup(ctrl_d, KeyContext::Editor),
            Some(CommandId::EditSelectNextOccurrence)
        );
        assert_eq!(km.lookup(ctrl_d, KeyContext::Terminal), None);
        assert_eq!(km.lookup(ctrl_d, KeyContext::Global), None);

        let ctrl_s = KeyChord::parse("Ctrl+S").unwrap();
        assert_eq!(
            km.lookup(ctrl_s, KeyContext::Editor),
            Some(CommandId::FileSave)
        );
        assert_eq!(
            km.lookup(ctrl_s, KeyContext::Terminal),
            Some(CommandId::FileSave)
        );

        assert_eq!(
            km.shortcut_hint_for(CommandId::EditRedo).as_deref(),
            Some("Ctrl+Shift+Z")
        );
        assert_eq!(
            km.shortcut_hint_for(CommandId::TerminalToggle).as_deref(),
            Some("Ctrl+`")
        );
    }

    #[test]
    fn remap_and_unbind_update_lookup_and_hints() {
        let toml = r#"
[[bindings]]
key = "Ctrl+Alt+B"
command = "view.toggle_sidebar"

[[bindings]]
key = "None"
command = "file.new_tab"

[[bindings]]
key = ""
command = "file.quick_open"
"#;
        let (km, warnings) = Keymap::from_toml(toml);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");

        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+B").unwrap(), KeyContext::Global),
            None
        );
        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+Alt+B").unwrap(), KeyContext::Global),
            Some(CommandId::ViewToggleFileTree)
        );
        assert_eq!(
            km.shortcut_hint_for(CommandId::ViewToggleFileTree)
                .as_deref(),
            Some("Ctrl+Alt+B")
        );

        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+N").unwrap(), KeyContext::Global),
            None
        );
        assert_eq!(km.shortcut_hint_for(CommandId::FileNewTab), None);
        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+P").unwrap(), KeyContext::Global),
            None
        );
        assert_eq!(km.shortcut_hint_for(CommandId::FileQuickOpen), None);
    }

    #[test]
    fn warnings_for_unknown_command_bad_chord_conflict_and_terminal_safety() {
        let toml = r#"
[[bindings]]
key = "Ctrl+X"
command = "nope.does_not_exist"

[[bindings]]
key = "Ctrl+F99"
command = "file.save"

[[bindings]]
key = "Ctrl+S"
command = "file.new_tab"

[[bindings]]
key = "Ctrl+C"
command = "terminal.clear"
when = "terminal"

[[bindings]]
key = "Ctrl+D"
command = "view.toggle_sidebar"
when = "global"
"#;
        let (km, warnings) = Keymap::from_toml(toml);
        assert_eq!(warnings.len(), 5, "warnings: {warnings:?}");
        assert_eq!(warnings[0].entry_index, Some(0));
        assert!(warnings[0].message.contains("Unknown command ID"));
        assert_eq!(warnings[1].entry_index, Some(1));
        assert!(warnings[1].message.contains("Invalid key"));
        assert_eq!(warnings[2].entry_index, Some(2));
        assert!(warnings[2].message.contains("conflicts"));
        assert_eq!(warnings[3].entry_index, Some(3));
        assert!(warnings[3].message.contains("SIGINT"));
        assert_eq!(warnings[4].entry_index, Some(4));
        assert!(warnings[4].message.contains("EOF"));

        // Conflict winner is the user override
        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+S").unwrap(), KeyContext::Global),
            Some(CommandId::FileNewTab)
        );
    }

    #[test]
    fn corrupt_toml_falls_back_without_overwriting_file() {
        let dir = TempDirGuard::new("corrupt");
        let path = dir.path.join("keybindings.toml");
        let broken = "[[bindings\nkey = \"Ctrl+S\"";
        fs::write(&path, broken).unwrap();

        let (km, warnings) = load_keybindings_from_path(&path);
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+S").unwrap(), KeyContext::Global),
            Some(CommandId::FileSave)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    }

    #[test]
    fn missing_file_returns_defaults_and_ensure_creates_template() {
        let dir = TempDirGuard::new("missing");
        let path = dir.path.join("keybindings.toml");
        let (km, warnings) = load_keybindings_from_path(&path);
        assert!(warnings.is_empty());
        assert_eq!(
            km.lookup(KeyChord::parse("Ctrl+S").unwrap(), KeyContext::Global),
            Some(CommandId::FileSave)
        );

        assert!(ensure_default_keybindings_file(&path).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, default_keybindings_toml());
        let (_, tpl_warnings) = Keymap::from_toml(&text);
        assert!(tpl_warnings.is_empty());
        assert!(!ensure_default_keybindings_file(&path).unwrap());

        save_keybindings_to_path(
            &path,
            "[[bindings]]\nkey = \"Ctrl+Alt+Q\"\ncommand = \"app.quit\"\n",
        )
        .unwrap();
        let (reloaded, rw) = load_keybindings_from_path(&path);
        assert!(rw.is_empty());
        assert_eq!(
            reloaded.lookup(KeyChord::parse("Ctrl+Alt+Q").unwrap(), KeyContext::Global),
            Some(CommandId::AppQuit)
        );
    }

    #[test]
    fn path_resolution_is_sibling_of_config() {
        assert_eq!(
            resolve_keybindings_path_for_config(Path::new("/home/u/.config/lumen/config.toml")),
            PathBuf::from("/home/u/.config/lumen/keybindings.toml")
        );
        assert_eq!(
            resolve_keybindings_path_with_env(
                false,
                Some(OsStr::new("/xdg")),
                Some(OsStr::new("/home/u")),
                None
            ),
            Some(PathBuf::from("/xdg/lumen/keybindings.toml"))
        );
    }
}
