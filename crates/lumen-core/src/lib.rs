pub mod bookmarks;
pub mod buffers;
pub mod commands;
pub mod config;
pub mod diagnostics;
pub mod editing;
pub mod encoding;
pub mod file_ops;
pub mod file_tree;
pub mod file_watcher;
pub mod folding;
pub mod git;
pub mod git_diff;
pub mod git_scm;
pub mod keybindings;
pub mod lsp_ui_helpers;
pub mod merge_conflict;
pub mod nav_history;
pub mod pane;
pub mod project_search;
pub mod projects;
pub mod recent_workspaces;
pub mod search;
pub mod selection;
pub mod semantic_tokens;
pub mod session;
pub mod snippets;
pub mod symbols_fallback;
pub mod syntax;
pub mod text_pos;
pub mod theme;
pub mod trust;
pub mod undo;
pub mod workspace;

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ropey::{Rope, RopeSlice};
use tree_sitter::{InputEdit, Parser, Point, Tree};

pub use buffers::{BufferId, BufferManager, TabInfo, TabMeta};
pub use commands::{
    CommandEntry, CommandId, CommandMatch, CommandMatcher, all_command_ids, builtin_commands,
    command_entry,
};
pub use config::{
    EditorConfig, GitConfig, LspConfig, LspServerConfig, LumenConfig, MergedConfigResult,
    SearchConfig, SessionConfig, TerminalConfig, ThemeConfig, UiConfig, WhitespaceRenderMode,
    config_path, default_config_toml, default_workspace_config_toml, ensure_default_config_file,
    ensure_default_workspace_config_file, load_config, load_config_from_path, load_merged_config,
    load_merged_config_from_paths, merge_toml_tables, parse_hex_color, parse_hex_color_or,
    resolve_config_path_with_env, save_config, save_config_to_path,
    strip_restricted_workspace_keys, workspace_config_path,
};
pub use diagnostics::{DiagnosticItem, DiagnosticSeverity, DiagnosticStore, normalize_path};
pub use encoding::{
    DecodedText, FileEncoding, LineEnding, decode_bytes, decode_bytes_as, encode_raw_str,
    encode_string, ensure_final_newline, trim_trailing_whitespace,
};
pub use file_tree::{FileTree, TreeRow};
pub use git::{GitFileStatusKind, GitStatusBadge, detect_git_branch, git_badge_for_status};
pub use git_diff::{
    DiffMarkers, GitHeadResult, GitHeadStatus, LineDiffKind, MAX_GIT_DIFF_BYTES,
    MAX_GIT_DIFF_LINES, compute_line_diff, compute_line_diff_guarded, exceeds_diff_caps,
    fetch_git_head_content, to_git_relative_path,
};
pub use keybindings::{
    BindingEntry, KeyChord, KeyContext, KeyToken, KeybindingsFile, Keymap, KeymapWarning,
    default_keybindings_toml, ensure_default_keybindings_file, keybindings_path, load_keybindings,
    load_keybindings_from_path, resolve_keybindings_path_for_config,
    resolve_keybindings_path_with_env, save_keybindings, save_keybindings_to_path,
};
pub use lsp_ui_helpers::{
    HoverBlock, HoverSpan, OutlineSymbol, OutlineSymbolNode, flatten_outline_nodes,
    flatten_outline_symbols, make_line_preview, parse_hover_markdown, read_line_preview,
    sort_outline_symbols, strip_lsp_snippet,
};
pub use nav_history::{NAV_HISTORY_CAP, NavLocation, NavigationHistory};
pub use pane::{
    ClosePaneTabOutcome, DEFAULT_SPLIT_RATIO, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneState,
    PaneViewState, SplitAxis, WorkspaceDividerLayout, WorkspaceLayoutState, WorkspaceLeafLayout,
    WorkspaceSplitNode,
};
pub use project_search::{
    DEFAULT_MAX_PER_FILE, DEFAULT_MAX_TOTAL_MATCHES, FileSearchGroup, MAX_PREVIEW_CHARS, SearchHit,
    SearchOptions, SearchReport, run_project_search, run_project_search_with_progress,
};
pub use projects::{
    PROJECTS_FILENAME, ProjectStore, SavedProject, projects_path, resolve_projects_path_with_env,
};
pub use search::{MatchSpan, SearchState};
pub use selection::Selection;
pub use semantic_tokens::{
    DocumentHighlightItem, DocumentHighlightKind, InlayHintItem, InlayHintKind,
    SemanticTokenLegend, SemanticTokenSpan,
};
pub use session::{
    LAST_WORKSPACE_FILENAME, SESSION_SCHEMA_VERSION, SavedLayout, SavedPane, SavedTerminalNode,
    SavedTerminalSession, SavedTerminalSplitAxis, SavedViewState, SavedWorkspaceNode,
    SavedWorkspacePane, SessionState, delete_session, last_workspace_path, load_last_workspace,
    load_last_workspace_from_path, load_session, load_session_from_path,
    resolve_session_dir_with_env, save_last_workspace, save_last_workspace_to_path, save_session,
    save_session_to_path, session_file_path, session_state_dir,
};
pub use syntax::{HighlightKind, Language, SyntaxHighlighter};
pub use text_pos::{
    BatchEditMeta, Utf16TextEdit, apply_utf16_edits_to_str, char_col_to_utf16,
    parse_line_col_target, utf16_to_char_col,
};
pub use theme::{
    Rgb, Rgba, ThemeColors, ThemePresetInfo, find_theme_preset, linear_to_srgb_channel,
    list_theme_presets, resolve_theme_colors, srgb_channel_to_linear,
};
pub use trust::{
    TRUSTED_WORKSPACES_FILENAME, TrustStore, canonicalize_workspace_path,
    resolve_trusted_workspaces_path_with_env, trusted_workspaces_path,
};
pub use undo::{EditOp, Transaction, UndoHistory};
pub use workspace::{IndexedFile, SearchMatch, WorkspaceIndex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEditMeta {
    pub start_char: usize,
    pub end_char: usize,
    pub inserted_chars: usize,
    pub cursor_before: usize,
    pub cursor_after: usize,
}

pub type TextEditMetadata = TextEditMeta;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParseStats {
    pub full_parses: u64,
    pub incremental_parses: u64,
    pub last_parse_bytes_read: usize,
    pub last_changed_ranges_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveKind {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

pub const MAX_CURSORS: usize = 200;

/// Process-wide unique content-generation tokens. Every Document state gets a value
/// never handed out before, so equal generations imply identical content/syntax
/// even across document replacement (reload) at the same buffer id.
pub(crate) fn next_content_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static DOC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file path cannot be empty",
        ));
    }
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "file path must include a file name",
        )
    })?;
    let parent_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if !parent_dir.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("parent directory does not exist: {}", parent_dir.display()),
        ));
    }

    let pid = std::process::id();
    let file_name_lossy = file_name.to_string_lossy();
    let (file, tmp_path) = loop {
        let counter = DOC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent_dir.join(format!(".{file_name_lossy}.lumen-tmp.{pid}.{counter}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => break (f, candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };

    let write_res = (|| -> io::Result<()> {
        let mut writer = BufWriter::new(file);
        writer.write_all(bytes)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

pub struct Document {
    pub(crate) rope: Rope,
    pub(crate) cursor_char: usize,
    pub(crate) selection_anchor: Option<usize>,
    pub(crate) preferred_col: Option<usize>,
    pub(crate) selections: Vec<Selection>,
    pub(crate) primary_index: usize,
    pub(crate) preferred_cols: Vec<Option<usize>>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) dirty: bool,
    pub(crate) undo_history: UndoHistory,
    pub(crate) language: Language,
    pub(crate) syntax_tree: Option<Tree>,
    pub(crate) parser: Option<Parser>,
    pub(crate) parse_stats: ParseStats,
    pub(crate) content_generation: u64,
    pub(crate) encoding: FileEncoding,
    pub(crate) line_ending: LineEnding,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Document {
    fn clone(&self) -> Self {
        Self {
            rope: self.rope.clone(),
            cursor_char: self.cursor_char,
            selection_anchor: self.selection_anchor,
            preferred_col: self.preferred_col,
            selections: self.selections.clone(),
            primary_index: self.primary_index,
            preferred_cols: self.preferred_cols.clone(),
            path: self.path.clone(),
            dirty: self.dirty,
            undo_history: self.undo_history.clone(),
            language: self.language,
            syntax_tree: self.syntax_tree.clone(),
            parser: Self::create_parser(self.language),
            parse_stats: self.parse_stats,
            content_generation: self.content_generation,
            encoding: self.encoding,
            line_ending: self.line_ending,
        }
    }
}

impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Document")
            .field("rope", &self.rope)
            .field("cursor_char", &self.cursor_char)
            .field("selection_anchor", &self.selection_anchor)
            .field("preferred_col", &self.preferred_col)
            .field("selections", &self.selections)
            .field("primary_index", &self.primary_index)
            .field("path", &self.path)
            .field("dirty", &self.dirty)
            .field("language", &self.language)
            .field("has_syntax_tree", &self.syntax_tree.is_some())
            .field("parse_stats", &self.parse_stats)
            .field("encoding", &self.encoding)
            .field("line_ending", &self.line_ending)
            .finish()
    }
}

impl Document {
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            cursor_char: 0,
            selection_anchor: None,
            preferred_col: None,
            selections: vec![Selection::caret(0)],
            primary_index: 0,
            preferred_cols: vec![None],
            path: None,
            dirty: false,
            undo_history: UndoHistory::new(),
            language: Language::PlainText,
            syntax_tree: None,
            parser: None,
            parse_stats: ParseStats::default(),
            content_generation: next_content_generation(),
            encoding: FileEncoding::Utf8,
            line_ending: LineEnding::Lf,
        }
    }

    pub fn from_text(text: &str) -> Self {
        let line_ending = LineEnding::detect(text);
        Self {
            rope: Rope::from_str(text),
            cursor_char: 0,
            selection_anchor: None,
            preferred_col: None,
            selections: vec![Selection::caret(0)],
            primary_index: 0,
            preferred_cols: vec![None],
            path: None,
            dirty: false,
            undo_history: UndoHistory::new(),
            language: Language::PlainText,
            syntax_tree: None,
            parser: None,
            parse_stats: ParseStats::default(),
            content_generation: next_content_generation(),
            encoding: FileEncoding::Utf8,
            line_ending,
        }
    }

    pub fn from_text_with_language(text: &str, language: Language) -> Self {
        let line_ending = LineEnding::detect(text);
        let mut doc = Self {
            rope: Rope::from_str(text),
            cursor_char: 0,
            selection_anchor: None,
            preferred_col: None,
            selections: vec![Selection::caret(0)],
            primary_index: 0,
            preferred_cols: vec![None],
            path: None,
            dirty: false,
            undo_history: UndoHistory::new(),
            language,
            syntax_tree: None,
            parser: None,
            parse_stats: ParseStats::default(),
            content_generation: next_content_generation(),
            encoding: FileEncoding::Utf8,
            line_ending,
        };
        if language != Language::PlainText {
            doc.full_parse();
        }
        doc
    }

    pub fn open_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let path_ref = path.as_ref();
        let bytes = std::fs::read(path_ref)?;
        let (encoding, text_slice) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            (FileEncoding::Utf8Bom, rest)
        } else {
            (FileEncoding::Utf8, bytes.as_slice())
        };
        let content = std::str::from_utf8(text_slice)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let line_ending = LineEnding::detect(content);
        let language = Language::from_path_and_content(Some(path_ref), content);
        let mut doc = Self {
            rope: Rope::from_str(content),
            cursor_char: 0,
            selection_anchor: None,
            preferred_col: None,
            selections: vec![Selection::caret(0)],
            primary_index: 0,
            preferred_cols: vec![None],
            path: Some(path_ref.to_path_buf()),
            dirty: false,
            undo_history: UndoHistory::new(),
            language,
            syntax_tree: None,
            parser: None,
            parse_stats: ParseStats::default(),
            content_generation: next_content_generation(),
            encoding,
            line_ending,
        };
        if language != Language::PlainText {
            doc.full_parse();
        }
        Ok(doc)
    }

    pub fn open_file_with_encoding<P: AsRef<Path>>(
        path: P,
        explicit_encoding: Option<FileEncoding>,
    ) -> io::Result<Self> {
        let path_ref = path.as_ref();
        let bytes = std::fs::read(path_ref)?;
        let decoded = match explicit_encoding {
            Some(enc) => decode_bytes_as(&bytes, enc),
            None => decode_bytes(&bytes),
        };
        let language = Language::from_path_and_content(Some(path_ref), &decoded.text);
        let mut doc = Self {
            rope: Rope::from_str(&decoded.text),
            cursor_char: 0,
            selection_anchor: None,
            preferred_col: None,
            selections: vec![Selection::caret(0)],
            primary_index: 0,
            preferred_cols: vec![None],
            path: Some(path_ref.to_path_buf()),
            dirty: false,
            undo_history: UndoHistory::new(),
            language,
            syntax_tree: None,
            parser: None,
            parse_stats: ParseStats::default(),
            content_generation: next_content_generation(),
            encoding: decoded.encoding,
            line_ending: decoded.line_ending,
        };
        if language != Language::PlainText {
            doc.full_parse();
        }
        Ok(doc)
    }

    pub fn reopen_with_encoding(&mut self, encoding: FileEncoding) -> io::Result<()> {
        let Some(path) = self.path.as_deref() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot reopen unnamed document without a path",
            ));
        };
        let bytes = std::fs::read(path)?;
        let decoded = decode_bytes_as(&bytes, encoding);
        let new_lang = Language::from_path_and_content(Some(path), &decoded.text);
        self.rope = Rope::from_str(&decoded.text);
        self.encoding = decoded.encoding;
        self.line_ending = decoded.line_ending;
        self.undo_history = UndoHistory::new();
        self.dirty = false;
        self.commit_single(0, None);
        self.language = new_lang;
        self.full_parse();
        Ok(())
    }

    pub fn encoding(&self) -> FileEncoding {
        self.encoding
    }

    pub fn set_encoding(&mut self, encoding: FileEncoding) {
        self.encoding = encoding;
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn set_line_ending(&mut self, eol: LineEnding) {
        self.line_ending = eol;
    }

    pub fn convert_line_ending(&mut self, eol: LineEnding) {
        self.line_ending = eol;
        let current = self.rope.to_string();
        let converted = LineEnding::apply_to_str(&current, eol);
        if converted != current {
            self.replace_all_text_undoable(&converted);
        }
    }

    pub(crate) fn replace_all_text_undoable(&mut self, new_text: &str) {
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let old_text = self.rope.to_string();
        if old_text == new_text {
            return;
        }
        let mut ops = Vec::with_capacity(2);
        if !old_text.is_empty() {
            let del_op = EditOp {
                pos_char: 0,
                text: old_text,
                is_insert: false,
            };
            self.apply_edit_op(&del_op, false);
            ops.push(del_op);
        }
        if !new_text.is_empty() {
            let ins_op = EditOp {
                pos_char: 0,
                text: new_text.to_string(),
                is_insert: true,
            };
            self.apply_edit_op(&ins_op, true);
            ops.push(ins_op);
        }
        let new_len = self.rope.len_chars();
        let clamped: Vec<(Selection, Option<usize>, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                (
                    Selection::new(s.anchor.min(new_len), s.head.min(new_len)),
                    None,
                    idx == before_primary,
                )
            })
            .collect();
        self.commit_items(clamped);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
    }

    fn prepare_text_for_save(&mut self, trim_trailing_ws: bool, insert_final_nl: bool) {
        if !trim_trailing_ws && !insert_final_nl {
            return;
        }
        let current = self.rope.to_string();
        let mut updated = if trim_trailing_ws {
            trim_trailing_whitespace(&current)
        } else {
            current.clone()
        };
        if insert_final_nl {
            updated = ensure_final_newline(&updated, self.line_ending).into_owned();
        }
        if updated != current {
            self.replace_all_text_undoable(&updated);
        }
    }

    pub fn save_file(&mut self) -> io::Result<()> {
        self.save_file_with_options(false, false)
    }

    pub fn save_file_with_options(
        &mut self,
        trim_trailing_ws: bool,
        insert_final_nl: bool,
    ) -> io::Result<()> {
        if self.path.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot save unnamed document without a path",
            ));
        }
        self.prepare_text_for_save(trim_trailing_ws, insert_final_nl);
        let text = self.rope.to_string();
        let bytes = encode_raw_str(&text, self.encoding);
        let path = self.path.as_deref().expect("checked path.is_none()");
        write_bytes_atomic(path, &bytes)?;
        self.undo_history.mark_saved();
        self.dirty = self.undo_history.is_dirty();
        Ok(())
    }

    pub fn save_file_as<P: AsRef<Path>>(&mut self, path: P) -> io::Result<()> {
        self.save_file_as_with_options(path, false, false)
    }

    pub fn save_file_as_with_options<P: AsRef<Path>>(
        &mut self,
        path: P,
        trim_trailing_ws: bool,
        insert_final_nl: bool,
    ) -> io::Result<()> {
        let path_buf = path.as_ref().to_path_buf();
        self.prepare_text_for_save(trim_trailing_ws, insert_final_nl);
        let text = self.rope.to_string();
        let bytes = encode_raw_str(&text, self.encoding);
        write_bytes_atomic(&path_buf, &bytes)?;
        let new_lang = Language::from_path_and_content(Some(&path_buf), &text);
        self.path = Some(path_buf);
        self.undo_history.mark_saved();
        self.dirty = self.undo_history.is_dirty();
        if new_lang != self.language {
            self.set_language(new_lang);
        }
        Ok(())
    }

    /// Monotonic counter bumped on every content/syntax mutation (edits, undo/redo,
    /// language changes). Used by renderers to cache shaped text.
    pub fn content_generation(&self) -> u64 {
        self.content_generation
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) {
        if self.language == language
            && (language == Language::PlainText || self.syntax_tree.is_some())
        {
            return;
        }
        self.language = language;
        self.full_parse();
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.syntax_tree.as_ref()
    }

    pub fn parse_stats(&self) -> ParseStats {
        self.parse_stats
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    pub fn primary_index(&self) -> usize {
        self.primary_index
    }

    pub fn primary_selection(&self) -> Selection {
        self.selections
            .get(self.primary_index)
            .copied()
            .unwrap_or_else(|| Selection::caret(self.cursor_char))
    }

    pub(crate) fn snap_char(&self, pos: usize) -> usize {
        let len = self.rope.len_chars();
        let mut clamped = pos.min(len);
        if clamped > 0
            && clamped < len
            && self.rope.char(clamped - 1) == '\r'
            && self.rope.char(clamped) == '\n'
        {
            clamped += 1;
        }
        clamped
    }

    pub(crate) fn sync_legacy_from_primary(&mut self) {
        let Some(primary) = self
            .selections
            .get(self.primary_index)
            .copied()
            .or_else(|| self.selections.first().copied())
        else {
            self.cursor_char = 0;
            self.selection_anchor = None;
            self.preferred_col = None;
            return;
        };
        let len = self.rope.len_chars();
        self.cursor_char = primary.head.min(len);
        self.selection_anchor = if primary.is_empty() {
            None
        } else {
            Some(primary.anchor.min(len))
        };
        self.preferred_col = self
            .preferred_cols
            .get(self.primary_index)
            .copied()
            .flatten();
    }

    pub(crate) fn commit_items(&mut self, mut items: Vec<(Selection, Option<usize>, bool)>) {
        if items.is_empty() {
            let pos = self.snap_char(self.cursor_char);
            items.push((Selection::caret(pos), self.preferred_col, true));
        }
        for (sel, _, _) in &mut items {
            sel.anchor = self.snap_char(sel.anchor);
            sel.head = self.snap_char(sel.head);
        }
        if !items.iter().any(|(_, _, primary)| *primary)
            && let Some(first) = items.first_mut()
        {
            first.2 = true;
        }
        items.sort_by_key(|(sel, _, _)| (sel.min(), sel.max(), sel.anchor, sel.head));
        let mut merged: Vec<(Selection, Option<usize>, bool)> = Vec::with_capacity(items.len());
        for (sel, pref, is_primary) in items {
            if let Some(last) = merged.last_mut() {
                let cur_min = last.0.min();
                let cur_max = last.0.max();
                let next_min = sel.min();
                let next_max = sel.max();
                if next_min <= cur_max {
                    let new_min = cur_min.min(next_min);
                    let new_max = cur_max.max(next_max);
                    let merged_primary = last.2 || is_primary;
                    let new_sel = if new_min == new_max {
                        Selection::caret(new_min)
                    } else if merged_primary {
                        let primary_sel = if is_primary && !last.2 {
                            sel
                        } else if last.2 && !is_primary {
                            last.0
                        } else if is_primary {
                            sel
                        } else {
                            last.0
                        };
                        if primary_sel.head >= primary_sel.anchor {
                            Selection::new(new_min, new_max)
                        } else {
                            Selection::new(new_max, new_min)
                        }
                    } else {
                        Selection::new(new_min, new_max)
                    };
                    let pref_choose = if is_primary && !last.2 {
                        pref
                    } else if last.2 {
                        last.1
                    } else {
                        last.1.or(pref)
                    };
                    last.0 = new_sel;
                    last.1 = pref_choose;
                    last.2 = merged_primary;
                    continue;
                }
            }
            merged.push((sel, pref, is_primary));
        }
        let primary_idx = merged
            .iter()
            .position(|(_, _, primary)| *primary)
            .unwrap_or(0);
        self.selections = merged.iter().map(|(s, _, _)| *s).collect();
        self.preferred_cols = merged.iter().map(|(_, p, _)| *p).collect();
        self.primary_index = primary_idx;
        self.sync_legacy_from_primary();
    }

    pub(crate) fn commit_single(&mut self, head: usize, anchor: Option<usize>) {
        let head = self.snap_char(head);
        let anchor = anchor.map(|a| self.snap_char(a)).unwrap_or(head);
        self.commit_items(vec![(Selection::new(anchor, head), None, true)]);
    }

    fn snap_pos(&self, pos: usize) -> usize {
        self.snap_char(pos)
    }

    pub fn selection_anchor(&self) -> Option<usize> {
        let sel = self.primary_selection();
        if sel.is_empty() {
            None
        } else {
            Some(sel.anchor)
        }
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let sel = self.primary_selection();
        if sel.is_empty() {
            None
        } else {
            Some(sel.range())
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        Some(self.rope.slice(start..end).to_string())
    }

    pub fn clear_selection(&mut self) {
        let items: Vec<_> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, sel)| (Selection::caret(sel.head), None, idx == self.primary_index))
            .collect();
        self.commit_items(items);
        self.undo_history.break_coalesce();
    }

    pub fn select_all(&mut self) {
        let len = self.rope.len_chars();
        if len == 0 {
            self.commit_single(0, None);
        } else {
            self.commit_single(len, Some(0));
        }
        self.undo_history.break_coalesce();
    }

    pub fn select_word_at(&mut self, char_idx: usize) {
        let len = self.rope.len_chars();
        if len == 0 {
            self.commit_single(0, None);
            return;
        }
        let clamped = char_idx.min(len);
        let probe = if clamped < len && Self::is_word_char(self.rope.char(clamped)) {
            clamped
        } else if clamped > 0 && Self::is_word_char(self.rope.char(clamped - 1)) {
            clamped - 1
        } else {
            let idx = clamped.min(len - 1);
            let ch = self.rope.char(idx);
            if Self::is_line_break_char(ch) {
                self.commit_single(clamped, None);
                return;
            }
            self.commit_single(idx + 1, Some(idx));
            return;
        };
        let mut start = probe;
        while start > 0 && Self::is_word_char(self.rope.char(start - 1)) {
            start -= 1;
        }
        let mut end = probe + 1;
        while end < len && Self::is_word_char(self.rope.char(end)) {
            end += 1;
        }
        self.commit_single(end, Some(start));
    }

    pub fn undo_history(&self) -> &UndoHistory {
        &self.undo_history
    }

    pub fn undo_history_mut(&mut self) -> &mut UndoHistory {
        &mut self.undo_history
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut specs: Vec<(usize, usize, String, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let (start, end) = sel.range();
                (start, end, s.to_string(), idx == before_primary)
            })
            .collect();
        specs.sort_by_key(|(start, end, _, _)| (*start, *end));
        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::with_capacity(specs.len());
        for (start, end, text, is_primary) in &specs {
            let start_adj = ((*start as isize) + delta).max(0) as usize;
            let inserted = text.chars().count();
            let new_pos = start_adj + inserted;
            delta += inserted as isize - (*end - *start) as isize;
            new_items.push((Selection::caret(new_pos), None, *is_primary));
        }
        let mut ops = Vec::new();
        for (start, end, text, _) in specs.iter().rev() {
            if *end > *start {
                let del_op = EditOp {
                    pos_char: *start,
                    text: self.rope.slice(*start..*end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
            if !text.is_empty() {
                let ins_op = EditOp {
                    pos_char: *start,
                    text: text.clone(),
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }
        let allow_coalesce =
            before_sels.len() == 1 && before_sels[0].is_empty() && s.chars().count() == 1;
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            allow_coalesce,
        );
        self.dirty = self.undo_history.is_dirty();
    }

    pub fn paste_str(&mut self, s: &str) {
        let normalized = normalize_line_endings(s);
        if normalized.is_empty() && !self.selections.iter().any(|s| !s.is_empty()) {
            return;
        }
        let texts: Vec<String> = if self.selections.len() > 1 {
            let trimmed = normalized.strip_suffix('\n').unwrap_or(&normalized);
            let lines: Vec<&str> = trimmed.split('\n').collect();
            if lines.len() == self.selections.len() {
                lines.into_iter().map(str::to_string).collect()
            } else {
                vec![normalized.clone(); self.selections.len()]
            }
        } else {
            vec![normalized.clone()]
        };
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut specs: Vec<(usize, usize, String, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let (start, end) = sel.range();
                (
                    start,
                    end,
                    texts.get(idx).cloned().unwrap_or_default(),
                    idx == before_primary,
                )
            })
            .collect();
        specs.sort_by_key(|(start, end, _, _)| (*start, *end));
        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::with_capacity(specs.len());
        for (start, end, text, is_primary) in &specs {
            let start_adj = ((*start as isize) + delta).max(0) as usize;
            let inserted = text.chars().count();
            let new_pos = start_adj + inserted;
            delta += inserted as isize - (*end - *start) as isize;
            new_items.push((Selection::caret(new_pos), None, *is_primary));
        }
        let mut ops = Vec::new();
        for (start, end, text, _) in specs.iter().rev() {
            if *end > *start {
                let del_op = EditOp {
                    pos_char: *start,
                    text: self.rope.slice(*start..*end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
            if !text.is_empty() {
                let ins_op = EditOp {
                    pos_char: *start,
                    text: text.clone(),
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        if !self.selections.iter().any(|s| !s.is_empty()) {
            return None;
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let mut removed = Vec::new();
        let mut specs: Vec<(usize, usize, usize, bool)> = Vec::new();
        for (idx, sel) in before_sels.iter().enumerate() {
            let (start, end) = sel.range();
            if end > start {
                removed.push(self.rope.slice(start..end).to_string());
            }
            specs.push((start, end, idx, idx == before_primary));
        }
        specs.sort_by_key(|(start, end, _, _)| (*start, *end));
        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::new();
        for (start, end, _, is_primary) in &specs {
            let start_adj = ((*start as isize) + delta).max(0) as usize;
            delta -= (*end - *start) as isize;
            new_items.push((Selection::caret(start_adj), None, *is_primary));
        }
        let mut ops = Vec::new();
        for (start, end, _, _) in specs.iter().rev() {
            if *end > *start {
                let del_op = EditOp {
                    pos_char: *start,
                    text: self.rope.slice(*start..*end).to_string(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
        }
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            false,
        );
        self.dirty = self.undo_history.is_dirty();
        if removed.len() == 1 {
            Some(removed.remove(0))
        } else {
            Some(removed.join("\n"))
        }
    }

    pub fn backspace(&mut self) {
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        struct Spec {
            start: usize,
            end: usize,
            delete: Option<(usize, usize, String)>,
            new_char: Option<usize>,
        }
        let mut specs: Vec<(usize, Spec, bool)> = Vec::new();
        for (idx, sel) in before_sels.iter().enumerate() {
            let (start, end) = sel.range();
            let is_primary = idx == before_primary;
            if end > start {
                let text = self.rope.slice(start..end).to_string();
                specs.push((
                    start,
                    Spec {
                        start,
                        end,
                        delete: Some((start, end, text)),
                        new_char: Some(start),
                    },
                    is_primary,
                ));
            } else if start > 0 {
                let remove_start = if start >= 2
                    && self.rope.char(start - 2) == '\r'
                    && self.rope.char(start - 1) == '\n'
                {
                    start - 2
                } else {
                    start - 1
                };
                let text = self.rope.slice(remove_start..start).to_string();
                specs.push((
                    remove_start,
                    Spec {
                        start: remove_start,
                        end: start,
                        delete: Some((remove_start, start, text)),
                        new_char: Some(remove_start),
                    },
                    is_primary,
                ));
            } else {
                specs.push((
                    start,
                    Spec {
                        start,
                        end,
                        delete: None,
                        new_char: Some(start),
                    },
                    is_primary,
                ));
            }
        }
        if !specs.iter().any(|(_, s, _)| s.delete.is_some()) {
            return;
        }
        specs.sort_by_key(|(start, spec, _)| (*start, spec.end));
        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::new();
        let mut allow_coalesce = before_sels.len() == 1 && before_sels[0].is_empty();
        for (_, spec, is_primary) in &specs {
            let base = spec.new_char.unwrap_or(spec.start);
            let new_pos = ((base as isize) + delta).max(0) as usize;
            if let Some((s, e, _)) = &spec.delete {
                delta -= (*e - *s) as isize;
                if *e - *s != 1 {
                    allow_coalesce = false;
                }
            }
            new_items.push((Selection::caret(new_pos), None, *is_primary));
        }
        let mut ops = Vec::new();
        for (_, spec, _) in specs.iter().rev() {
            if let Some((s, e, text)) = &spec.delete {
                let del_op = EditOp {
                    pos_char: *s,
                    text: text.clone(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
                let _ = e;
            }
        }
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            allow_coalesce,
        );
        self.dirty = self.undo_history.is_dirty();
    }

    pub fn delete(&mut self) {
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        struct Spec {
            start: usize,
            end: usize,
            delete: Option<(usize, usize, String)>,
            new_char: Option<usize>,
        }
        let len_chars = self.rope.len_chars();
        let mut specs: Vec<(usize, Spec, bool)> = Vec::new();
        for (idx, sel) in before_sels.iter().enumerate() {
            let (start, end) = sel.range();
            let is_primary = idx == before_primary;
            if end > start {
                let text = self.rope.slice(start..end).to_string();
                specs.push((
                    start,
                    Spec {
                        start,
                        end,
                        delete: Some((start, end, text)),
                        new_char: Some(start),
                    },
                    is_primary,
                ));
            } else if start < len_chars {
                let remove_end = if start + 1 < len_chars
                    && self.rope.char(start) == '\r'
                    && self.rope.char(start + 1) == '\n'
                {
                    start + 2
                } else {
                    start + 1
                };
                let text = self.rope.slice(start..remove_end).to_string();
                specs.push((
                    start,
                    Spec {
                        start,
                        end: remove_end,
                        delete: Some((start, remove_end, text)),
                        new_char: Some(start),
                    },
                    is_primary,
                ));
            } else {
                specs.push((
                    start,
                    Spec {
                        start,
                        end,
                        delete: None,
                        new_char: Some(start),
                    },
                    is_primary,
                ));
            }
        }
        if !specs.iter().any(|(_, s, _)| s.delete.is_some()) {
            return;
        }
        specs.sort_by_key(|(start, spec, _)| (*start, spec.end));
        let mut delta: isize = 0;
        let mut new_items: Vec<(Selection, Option<usize>, bool)> = Vec::new();
        let mut allow_coalesce = before_sels.len() == 1 && before_sels[0].is_empty();
        for (_, spec, is_primary) in &specs {
            let base = spec.new_char.unwrap_or(spec.start);
            let new_pos = ((base as isize) + delta).max(0) as usize;
            if let Some((s, e, _)) = &spec.delete {
                delta -= (*e - *s) as isize;
                if *e - *s != 1 {
                    allow_coalesce = false;
                }
            }
            new_items.push((Selection::caret(new_pos), None, *is_primary));
        }
        let mut ops = Vec::new();
        for (_, spec, _) in specs.iter().rev() {
            if let Some((s, e, text)) = &spec.delete {
                let del_op = EditOp {
                    pos_char: *s,
                    text: text.clone(),
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
                let _ = e;
            }
        }
        self.commit_items(new_items);
        self.undo_history.record_with_selections(
            ops,
            before_sels,
            before_primary,
            self.selections.clone(),
            self.primary_index,
            allow_coalesce,
        );
        self.dirty = self.undo_history.is_dirty();
    }

    pub fn undo(&mut self) -> bool {
        let Some(tx) = self.undo_history.take_for_undo() else {
            return false;
        };
        for op in tx.ops.iter().rev() {
            self.apply_edit_op(op, !op.is_insert);
        }
        let len = self.rope.len_chars();
        if !tx.selections_before.is_empty() {
            self.selections = tx
                .selections_before
                .iter()
                .map(|s| {
                    let a = self.snap_pos(s.anchor.min(len));
                    let h = self.snap_pos(s.head.min(len));
                    Selection::new(a, h)
                })
                .collect();
            self.primary_index = tx.primary_before.min(self.selections.len() - 1);
            self.preferred_cols = vec![None; self.selections.len()];
            self.sync_legacy_from_primary();
        } else {
            self.cursor_char = tx.cursor_before.min(len);
            self.selection_anchor = tx.selection_before.map(|a| a.min(len));
            self.commit_single(self.cursor_char, self.selection_anchor);
        }
        self.undo_history.finish_undo(tx);
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(tx) = self.undo_history.take_for_redo() else {
            return false;
        };
        for op in &tx.ops {
            self.apply_edit_op(op, op.is_insert);
        }
        let len = self.rope.len_chars();
        if !tx.selections_after.is_empty() {
            self.selections = tx
                .selections_after
                .iter()
                .map(|s| {
                    let a = self.snap_pos(s.anchor.min(len));
                    let h = self.snap_pos(s.head.min(len));
                    Selection::new(a, h)
                })
                .collect();
            self.primary_index = tx.primary_after.min(self.selections.len() - 1);
            self.preferred_cols = vec![None; self.selections.len()];
            self.sync_legacy_from_primary();
        } else {
            self.cursor_char = tx.cursor_after.min(len);
            self.selection_anchor = tx.selection_after.map(|a| a.min(len));
            self.commit_single(self.cursor_char, self.selection_anchor);
        }
        self.undo_history.finish_redo(tx);
        self.dirty = self.undo_history.is_dirty();
        true
    }

    pub fn move_left(&mut self) {
        self.move_selections(MoveKind::Left, false);
    }

    pub fn move_right(&mut self) {
        self.move_selections(MoveKind::Right, false);
    }

    pub fn move_up(&mut self) {
        self.move_selections(MoveKind::Up, false);
    }

    pub fn move_down(&mut self) {
        self.move_selections(MoveKind::Down, false);
    }

    pub fn move_left_with_selection(&mut self, extend_selection: bool) {
        self.move_selections(MoveKind::Left, extend_selection);
    }

    pub fn move_right_with_selection(&mut self, extend_selection: bool) {
        self.move_selections(MoveKind::Right, extend_selection);
    }

    pub fn move_up_with_selection(&mut self, extend_selection: bool) {
        self.move_selections(MoveKind::Up, extend_selection);
    }

    pub fn move_down_with_selection(&mut self, extend_selection: bool) {
        self.move_selections(MoveKind::Down, extend_selection);
    }

    pub fn move_home_with_selection(&mut self, extend_selection: bool) {
        self.move_selections(MoveKind::Home, extend_selection);
    }

    pub fn move_end_with_selection(&mut self, extend_selection: bool) {
        self.move_selections(MoveKind::End, extend_selection);
    }

    fn move_left_head(&self, head: usize) -> usize {
        if head == 0 {
            return 0;
        }
        if head >= 2 && self.rope.char(head - 2) == '\r' && self.rope.char(head - 1) == '\n' {
            head - 2
        } else {
            head - 1
        }
    }

    fn move_right_head(&self, head: usize) -> usize {
        let len = self.rope.len_chars();
        if head >= len {
            return len;
        }
        if head + 1 < len && self.rope.char(head) == '\r' && self.rope.char(head + 1) == '\n' {
            head + 2
        } else {
            head + 1
        }
    }

    fn move_selections(&mut self, kind: MoveKind, extend_selection: bool) {
        let before_pref = self.preferred_cols.clone();
        let mut items: Vec<(Selection, Option<usize>, bool)> = Vec::new();
        for (idx, sel) in self.selections.iter().copied().enumerate() {
            let is_primary = idx == self.primary_index;
            let (anchor, head, pref) = match kind {
                MoveKind::Left => {
                    if !extend_selection && !sel.is_empty() {
                        (None, sel.min(), None)
                    } else {
                        let head = self.move_left_head(sel.head);
                        (extend_selection.then_some(sel.anchor), head, None)
                    }
                }
                MoveKind::Right => {
                    if !extend_selection && !sel.is_empty() {
                        (None, sel.max(), None)
                    } else {
                        let head = self.move_right_head(sel.head);
                        (extend_selection.then_some(sel.anchor), head, None)
                    }
                }
                MoveKind::Home => {
                    let line = self.rope.char_to_line(sel.head);
                    let head = self.rope.line_to_char(line);
                    (extend_selection.then_some(sel.anchor), head, None)
                }
                MoveKind::End => {
                    let line = self.rope.char_to_line(sel.head);
                    let head = self.rope.line_to_char(line) + self.line_len_chars(line);
                    (extend_selection.then_some(sel.anchor), head, None)
                }
                MoveKind::Up | MoveKind::Down => {
                    let delta: isize = if matches!(kind, MoveKind::Up) { -1 } else { 1 };
                    let line = self.rope.char_to_line(sel.head);
                    let col = sel.head - self.rope.line_to_char(line);
                    let pref = before_pref.get(idx).copied().flatten().unwrap_or(col);
                    let target_line = (line as isize + delta)
                        .clamp(0, self.len_lines().saturating_sub(1) as isize)
                        as usize;
                    let clamped_col = pref.min(self.line_len_chars(target_line));
                    let head = self.rope.line_to_char(target_line) + clamped_col;
                    (extend_selection.then_some(sel.anchor), head, Some(pref))
                }
            };
            let selection = match anchor {
                Some(a) => Selection::new(a, head),
                None => Selection::caret(head),
            };
            items.push((selection, pref, is_primary));
        }
        self.commit_items(items);
        self.undo_history.break_coalesce();
    }

    pub fn set_cursor_char(&mut self, char_idx: usize, extend_selection: bool) {
        let clamped = char_idx.min(self.rope.len_chars());
        let anchor = if extend_selection {
            Some(self.primary_selection().anchor)
        } else {
            None
        };
        self.commit_single(clamped, anchor);
        self.undo_history.break_coalesce();
    }

    pub fn add_cursor_at(&mut self, char_idx: usize) {
        let pos = self.snap_char(char_idx);
        let existing = self
            .selections
            .iter()
            .position(|s| s.is_empty() && s.head == pos);
        if let Some(idx) = existing
            && self.selections.len() > 1
        {
            self.selections.remove(idx);
            let new_primary = if idx < self.primary_index {
                self.primary_index - 1
            } else {
                self.primary_index
                    .min(self.selections.len().saturating_sub(1))
            };
            self.primary_index = new_primary;
            let mut pref = self.preferred_cols.clone();
            if idx < pref.len() {
                pref.remove(idx);
            }
            self.preferred_cols = pref;
            self.sync_legacy_from_primary();
            self.undo_history.break_coalesce();
            return;
        }
        if self.selections.len() >= MAX_CURSORS {
            return;
        }
        let existing_primary = self.primary_index;
        let mut items: Vec<(Selection, Option<usize>, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, sel)| (*sel, self.preferred_cols.get(idx).copied().flatten(), false))
            .collect();
        let _ = existing_primary;
        items.push((Selection::caret(pos), None, true));
        self.commit_items(items);
        self.undo_history.break_coalesce();
    }

    pub fn add_cursor_vertical(&mut self, delta_lines: isize) {
        if self.selections.len() >= MAX_CURSORS {
            return;
        }
        let primary = self.primary_selection();
        let line = self.rope.char_to_line(primary.head);
        let col = primary.head - self.rope.line_to_char(line);
        let pref = self
            .preferred_cols
            .get(self.primary_index)
            .copied()
            .flatten()
            .unwrap_or(col);
        let max_line = self.len_lines().saturating_sub(1) as isize;
        let target_line = line as isize + delta_lines;
        if target_line < 0 || target_line > max_line {
            return;
        }
        let target_line = target_line as usize;
        let clamped_col = pref.min(self.line_len_chars(target_line));
        let target = self.rope.line_to_char(target_line) + clamped_col;
        if self
            .selections
            .iter()
            .any(|s| s.head == target && s.is_empty())
        {
            return;
        }
        let mut items: Vec<(Selection, Option<usize>, bool)> = self
            .selections
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let p = if idx == self.primary_index {
                    Some(pref)
                } else {
                    self.preferred_cols.get(idx).copied().flatten()
                };
                (*sel, p, false)
            })
            .collect();
        items.push((Selection::caret(target), Some(pref), true));
        self.commit_items(items);
        self.undo_history.break_coalesce();
    }

    fn word_range_for_head(&self, head: usize) -> Option<(usize, usize)> {
        let len = self.rope.len_chars();
        if len == 0 {
            return None;
        }
        let pos = head.min(len);
        let probe = if pos < len && Self::is_word_char(self.rope.char(pos)) {
            pos
        } else if pos > 0 && Self::is_word_char(self.rope.char(pos - 1)) {
            pos - 1
        } else {
            return None;
        };
        let mut start = probe;
        while start > 0 && Self::is_word_char(self.rope.char(start - 1)) {
            start -= 1;
        }
        let mut end = probe + 1;
        while end < len && Self::is_word_char(self.rope.char(end)) {
            end += 1;
        }
        Some((start, end))
    }

    pub fn select_next_occurrence(&mut self) -> bool {
        if self.selections.len() >= MAX_CURSORS {
            return false;
        }
        let primary = self.primary_selection();
        if primary.is_empty() {
            let Some((start, end)) = self.word_range_for_head(primary.head) else {
                return false;
            };
            let mut items: Vec<(Selection, Option<usize>, bool)> = self
                .selections
                .iter()
                .enumerate()
                .map(|(idx, sel)| {
                    if idx == self.primary_index {
                        (Selection::new(start, end), None, true)
                    } else {
                        (*sel, self.preferred_cols.get(idx).copied().flatten(), false)
                    }
                })
                .collect();
            items.sort_by_key(|(s, _, _)| (s.min(), s.max()));
            self.commit_items(items);
            self.undo_history.break_coalesce();
            return true;
        }
        let (pstart, pend) = primary.range();
        let needle = self.rope.slice(pstart..pend).to_string();
        if needle.is_empty() {
            return false;
        }
        let needle_chars = needle.chars().count();
        let total = self.rope.len_chars();
        let text = self.rope.to_string();
        let pstart_byte = self.rope.char_to_byte(pstart);
        let pend_byte = self.rope.char_to_byte(pend);
        for (bound_start_byte, bound_end_byte, mut char_pos) in
            [(pend_byte, text.len(), pend), (0, pstart_byte, 0)]
        {
            let mut byte_pos = bound_start_byte;
            while byte_pos < bound_end_byte {
                let Some(rel) = text[byte_pos..bound_end_byte].find(&needle) else {
                    break;
                };
                let match_byte = byte_pos + rel;
                if !text.is_char_boundary(match_byte) {
                    let next_byte = match_byte + 1;
                    let mut safe = next_byte;
                    while safe < bound_end_byte && !text.is_char_boundary(safe) {
                        safe += 1;
                    }
                    char_pos += text[byte_pos..safe].chars().count();
                    byte_pos = safe;
                    continue;
                }
                let abs_start = char_pos + text[byte_pos..match_byte].chars().count();
                let abs_end = abs_start + needle_chars;
                if abs_end > total {
                    break;
                }
                let already = self.selections.iter().any(|s| {
                    let (a, b) = s.range();
                    abs_start < b && abs_end > a
                });
                if !already {
                    let mut items: Vec<(Selection, Option<usize>, bool)> = self
                        .selections
                        .iter()
                        .enumerate()
                        .map(|(idx, sel)| {
                            (*sel, self.preferred_cols.get(idx).copied().flatten(), false)
                        })
                        .collect();
                    items.push((Selection::new(abs_start, abs_end), None, true));
                    self.commit_items(items);
                    self.undo_history.break_coalesce();
                    return true;
                }
                let mut next_byte = match_byte + 1;
                while next_byte < bound_end_byte && !text.is_char_boundary(next_byte) {
                    next_byte += 1;
                }
                char_pos = abs_start + text[match_byte..next_byte].chars().count();
                byte_pos = next_byte;
            }
        }
        false
    }

    pub fn select_all_occurrences(&mut self, max_cursors: usize) -> usize {
        let cap = max_cursors.clamp(1, MAX_CURSORS);
        let primary = self.primary_selection();
        let needle = if primary.is_empty() {
            let Some((start, end)) = self.word_range_for_head(primary.head) else {
                return 0;
            };
            self.rope.slice(start..end).to_string()
        } else {
            let (start, end) = primary.range();
            self.rope.slice(start..end).to_string()
        };
        if needle.is_empty() {
            return 0;
        }
        let needle_chars = needle.chars().count();
        let text = self.rope.to_string();
        let mut matches: Vec<(usize, usize)> = Vec::new();
        let mut byte_pos = 0usize;
        let mut char_pos = 0usize;
        while matches.len() < cap && byte_pos <= text.len() {
            let Some(rel) = text[byte_pos..].find(&needle) else {
                break;
            };
            let start_byte = byte_pos + rel;
            if !text.is_char_boundary(start_byte) {
                let mut safe = start_byte + 1;
                while safe < text.len() && !text.is_char_boundary(safe) {
                    safe += 1;
                }
                char_pos += text[byte_pos..safe].chars().count();
                byte_pos = safe;
                continue;
            }
            let start_char = char_pos + text[byte_pos..start_byte].chars().count();
            let end_char = start_char + needle_chars;
            matches.push((start_char, end_char));
            byte_pos = start_byte + needle.len();
            char_pos = end_char;
        }
        if matches.is_empty() {
            return 0;
        }
        let primary_match_idx = if !primary.is_empty() {
            matches
                .iter()
                .position(|&(s, e)| s == primary.min() && e == primary.max())
        } else {
            None
        };
        let primary_target = primary_match_idx.unwrap_or(0);
        let items: Vec<(Selection, Option<usize>, bool)> = matches
            .iter()
            .enumerate()
            .map(|(idx, &(s, e))| (Selection::new(s, e), None, idx == primary_target))
            .collect();
        self.commit_items(items);
        self.undo_history.break_coalesce();
        self.selections.len()
    }

    pub fn collapse_to_primary_cursor(&mut self) {
        let primary = self.primary_selection();
        self.commit_single(primary.head, None);
        self.undo_history.break_coalesce();
    }

    pub fn set_selections_clamped(&mut self, selections: &[Selection], primary_index: usize) {
        if selections.is_empty() {
            self.commit_single(self.cursor_char, None);
            return;
        }
        let capped = selections.len().min(MAX_CURSORS);
        let primary_idx = primary_index.min(selections.len() - 1);
        let mut indices: Vec<usize> = (0..capped).collect();
        if !indices.contains(&primary_idx) {
            indices.pop();
            indices.push(primary_idx);
        }
        let items: Vec<(Selection, Option<usize>, bool)> = indices
            .into_iter()
            .map(|idx| (selections[idx], None, idx == primary_idx))
            .collect();
        self.commit_items(items);
    }

    pub(crate) fn apply_edit_op(&mut self, op: &EditOp, is_insert: bool) {
        self.content_generation = next_content_generation();
        if is_insert {
            let pending_edit = if self.syntax_tree.is_some() {
                let start_byte = self.rope.char_to_byte(op.pos_char);
                let start_position = rope_point_at_byte(&self.rope, start_byte);
                let new_end_byte = start_byte + op.text.len();
                let new_end_position = advance_point(start_position, op.text.as_bytes());
                Some(InputEdit {
                    start_byte,
                    old_end_byte: start_byte,
                    new_end_byte,
                    start_position,
                    old_end_position: start_position,
                    new_end_position,
                })
            } else {
                None
            };
            self.rope.insert(op.pos_char, &op.text);
            if let Some(edit) = pending_edit {
                self.apply_incremental_edit(edit);
            }
        } else {
            let end_char = op.pos_char + op.text.chars().count();
            let pending_edit = if self.syntax_tree.is_some() {
                let start_byte = self.rope.char_to_byte(op.pos_char);
                let old_end_byte = self.rope.char_to_byte(end_char);
                let start_position = rope_point_at_byte(&self.rope, start_byte);
                let mut old_end_position = start_position;
                for chunk in self.rope.byte_slice(start_byte..old_end_byte).chunks() {
                    old_end_position = advance_point(old_end_position, chunk.as_bytes());
                }
                Some(InputEdit {
                    start_byte,
                    old_end_byte,
                    new_end_byte: start_byte,
                    start_position,
                    old_end_position,
                    new_end_position: start_position,
                })
            } else {
                None
            };
            self.rope.remove(op.pos_char..end_char);
            if let Some(edit) = pending_edit {
                self.apply_incremental_edit(edit);
            }
        }
    }

    pub fn line_col(&self) -> (usize, usize) {
        let line = self.rope.char_to_line(self.cursor_char);
        let col = self.cursor_char - self.rope.line_to_char(line);
        (line, col)
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    pub fn cursor_char(&self) -> usize {
        self.cursor_char
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn line_str(&self, line_idx: usize) -> Option<String> {
        let slice = self.rope.get_line(line_idx)?;
        let usable_len = Self::usable_line_len_chars(slice);
        Some(slice.slice(..usable_len).to_string())
    }

    pub fn line_len_chars(&self, line_idx: usize) -> usize {
        match self.rope.get_line(line_idx) {
            Some(slice) => Self::usable_line_len_chars(slice),
            None => 0,
        }
    }

    /// Appends at most `max_chars` characters of line `line_idx` (excluding the line
    /// terminator) to `out`. Returns the number of characters appended.
    pub fn append_line_prefix(&self, line_idx: usize, max_chars: usize, out: &mut String) -> usize {
        let Some(slice) = self.rope.get_line(line_idx) else {
            return 0;
        };
        let usable = Self::usable_line_len_chars(slice).min(max_chars);
        for chunk in slice.slice(..usable).chunks() {
            out.push_str(chunk);
        }
        usable
    }

    /// Byte length of the first `max_chars` characters of the line (clamped to usable length).
    pub(crate) fn line_prefix_byte_len(&self, line_idx: usize, max_chars: usize) -> usize {
        let Some(slice) = self.rope.get_line(line_idx) else {
            return 0;
        };
        let usable = Self::usable_line_len_chars(slice).min(max_chars);
        slice.char_to_byte(usable)
    }

    pub(crate) fn line_usable_byte_len(&self, line_idx: usize) -> usize {
        let Some(slice) = self.rope.get_line(line_idx) else {
            return 0;
        };
        let usable_chars = Self::usable_line_len_chars(slice);
        slice.char_to_byte(usable_chars)
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn file_name(&self) -> &str {
        self.path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("untitled")
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn set_cursor_line_col(&mut self, line: usize, col: usize) {
        let clamped_line = line.min(self.len_lines().saturating_sub(1));
        let clamped_col = col.min(self.line_len_chars(clamped_line));
        let pos = self.rope.line_to_char(clamped_line) + clamped_col;
        self.commit_single(pos, None);
        self.undo_history.break_coalesce();
    }

    fn edit_position_to_char(&self, line: usize, utf16_col: u32) -> usize {
        let total_lines = self.len_lines();
        if total_lines == 0 {
            return 0;
        }
        let clamped_line = line.min(total_lines - 1);
        let char_col = match self.line_str(clamped_line) {
            Some(line_str) => crate::text_pos::utf16_to_char_col(&line_str, utf16_col),
            None => 0,
        };
        self.rope.line_to_char(clamped_line) + char_col
    }

    /// Applies an LSP-style UTF-16 text edit range as one atomic undo transaction,
    /// updating the incremental tree-sitter tree and cursor.
    pub fn apply_text_edit_range<
        L1: TryInto<usize> + Copy,
        U1: TryInto<usize> + Copy,
        L2: TryInto<usize> + Copy,
        U2: TryInto<usize> + Copy,
    >(
        &mut self,
        start_line: L1,
        start_utf16: U1,
        end_line: L2,
        end_utf16: U2,
        new_text: &str,
    ) -> TextEditMeta {
        let start_line = start_line.try_into().unwrap_or(0);
        let end_line = end_line.try_into().unwrap_or(start_line);
        let start_utf16 = start_utf16.try_into().unwrap_or(0).min(u32::MAX as usize) as u32;
        let end_utf16 = end_utf16.try_into().unwrap_or(0).min(u32::MAX as usize) as u32;
        let mut start_char = self.edit_position_to_char(start_line, start_utf16);
        let mut end_char = self.edit_position_to_char(end_line, end_utf16);
        if end_char < start_char {
            std::mem::swap(&mut start_char, &mut end_char);
        }
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let cursor_before = self.cursor_char;
        let old_text = self.rope.slice(start_char..end_char).to_string();
        let mut ops = Vec::with_capacity(2);
        if !old_text.is_empty() {
            let del_op = EditOp {
                pos_char: start_char,
                text: old_text,
                is_insert: false,
            };
            self.apply_edit_op(&del_op, false);
            ops.push(del_op);
        }
        if !new_text.is_empty() {
            let ins_op = EditOp {
                pos_char: start_char,
                text: new_text.to_string(),
                is_insert: true,
            };
            self.apply_edit_op(&ins_op, true);
            ops.push(ins_op);
        }
        let inserted_chars = new_text.chars().count();
        let cursor_after = (start_char + inserted_chars).min(self.rope.len_chars());
        self.commit_single(cursor_after, None);
        if !ops.is_empty() {
            self.undo_history.record_with_selections(
                ops,
                before_sels,
                before_primary,
                self.selections.clone(),
                self.primary_index,
                false,
            );
            self.dirty = self.undo_history.is_dirty();
        }
        TextEditMeta {
            start_char,
            end_char,
            inserted_chars,
            cursor_before,
            cursor_after: self.cursor_char,
        }
    }

    /// Applies multiple UTF-16 LSP text edits as one atomic undoable transaction,
    /// sorting in reverse document order, rejecting overlaps/out-of-bounds edits, and
    /// keeping incremental tree-sitter state in sync.
    pub fn apply_batch_utf16_edits(
        &mut self,
        mut edits: Vec<crate::text_pos::Utf16TextEdit>,
    ) -> Result<crate::text_pos::BatchEditMeta, String> {
        let old_char_len = self.len_chars();
        let before_sels = self.selections.clone();
        let before_primary = self.primary_index;
        let cursor_before = self.cursor_char;
        if edits.is_empty() {
            return Ok(crate::text_pos::BatchEditMeta {
                edit_count: 0,
                old_char_len,
                new_char_len: old_char_len,
                cursor_before,
                cursor_after: self.cursor_char,
            });
        }
        let total_lines = self.len_lines();
        let mut resolved: Vec<(usize, usize, usize, usize, String)> =
            Vec::with_capacity(edits.len());
        for (idx, edit) in edits.iter().enumerate() {
            if edit.start_line >= total_lines || edit.end_line >= total_lines {
                return Err(format!("edit {idx} line out of bounds"));
            }
            let start_str = self.line_str(edit.start_line).unwrap_or_default();
            let end_str = self.line_str(edit.end_line).unwrap_or_default();
            let start_u16_len = crate::text_pos::char_col_to_utf16(&start_str, usize::MAX);
            let end_u16_len = crate::text_pos::char_col_to_utf16(&end_str, usize::MAX);
            if edit.start_utf16 > start_u16_len || edit.end_utf16 > end_u16_len {
                return Err(format!("edit {idx} UTF-16 column out of bounds"));
            }
            let start_col = crate::text_pos::utf16_to_char_col(&start_str, edit.start_utf16);
            let end_col = crate::text_pos::utf16_to_char_col(&end_str, edit.end_utf16);
            let start_char = self.rope.line_to_char(edit.start_line) + start_col;
            let end_char = self.rope.line_to_char(edit.end_line) + end_col;
            if end_char < start_char {
                return Err(format!("edit {idx} has end before start"));
            }
            resolved.push((
                start_char,
                end_char,
                edit.start_line,
                edit.start_utf16 as usize,
                edit.new_text.clone(),
            ));
        }
        let mut check: Vec<(usize, usize)> = resolved.iter().map(|(s, e, ..)| (*s, *e)).collect();
        check.sort_by_key(|(s, e)| (*s, *e));
        for pair in check.windows(2) {
            if pair[1].0 < pair[0].1 {
                return Err("overlapping edits".to_string());
            }
        }
        let edit_count_total = edits.len();
        edits.clear();
        resolved.sort_by_key(|(s, e, line, col, _)| std::cmp::Reverse((*e, *line, *col, *s)));
        let mut ops = Vec::with_capacity(resolved.len() * 2);
        for (start_char, end_char, _, _, new_text) in resolved {
            let old_text = self.rope.slice(start_char..end_char).to_string();
            if !old_text.is_empty() {
                let del_op = EditOp {
                    pos_char: start_char,
                    text: old_text,
                    is_insert: false,
                };
                self.apply_edit_op(&del_op, false);
                ops.push(del_op);
            }
            if !new_text.is_empty() {
                let ins_op = EditOp {
                    pos_char: start_char,
                    text: new_text,
                    is_insert: true,
                };
                self.apply_edit_op(&ins_op, true);
                ops.push(ins_op);
            }
        }
        let new_char_len = self.rope.len_chars();
        let clamped_items: Vec<(Selection, Option<usize>, bool)> = before_sels
            .iter()
            .enumerate()
            .map(|(idx, sel)| {
                let a = sel.anchor.min(new_char_len);
                let h = sel.head.min(new_char_len);
                (Selection::new(a, h), None, idx == before_primary)
            })
            .collect();
        self.commit_items(clamped_items);
        if !ops.is_empty() {
            self.undo_history.record_with_selections(
                ops,
                before_sels,
                before_primary,
                self.selections.clone(),
                self.primary_index,
                false,
            );
            self.dirty = self.undo_history.is_dirty();
            return Ok(crate::text_pos::BatchEditMeta {
                edit_count: edit_count_total,
                old_char_len,
                new_char_len,
                cursor_before,
                cursor_after: self.cursor_char,
            });
        }
        Ok(crate::text_pos::BatchEditMeta {
            edit_count: 0,
            old_char_len,
            new_char_len,
            cursor_before,
            cursor_after: self.cursor_char,
        })
    }

    fn create_parser(language: Language) -> Option<Parser> {
        let ts_lang = language.ts_language()?;
        let mut parser = Parser::new();
        parser
            .set_language(&ts_lang)
            .expect("tree-sitter grammar ABI must be compatible");
        Some(parser)
    }

    fn full_parse(&mut self) {
        self.content_generation = next_content_generation();
        self.parser = Self::create_parser(self.language);
        let Some(parser) = self.parser.as_mut() else {
            self.syntax_tree = None;
            self.parse_stats.last_parse_bytes_read = 0;
            self.parse_stats.last_changed_ranges_count = 0;
            return;
        };
        let (tree, bytes_read) = Self::parse_rope_with_parser(parser, &self.rope, None);
        self.syntax_tree = tree;
        self.parse_stats.full_parses += 1;
        self.parse_stats.last_parse_bytes_read = bytes_read;
        self.parse_stats.last_changed_ranges_count = 0;
    }

    fn apply_incremental_edit(&mut self, edit: InputEdit) {
        let (Some(mut old_tree), Some(parser)) = (self.syntax_tree.take(), self.parser.as_mut())
        else {
            return;
        };
        old_tree.edit(&edit);
        let (new_tree, bytes_read) =
            Self::parse_rope_with_parser(parser, &self.rope, Some(&old_tree));
        let changed_ranges_count = match &new_tree {
            Some(nt) => old_tree.changed_ranges(nt).count(),
            None => 0,
        };
        self.syntax_tree = new_tree;
        self.parse_stats.incremental_parses += 1;
        self.parse_stats.last_parse_bytes_read = bytes_read;
        self.parse_stats.last_changed_ranges_count = changed_ranges_count;
    }

    fn parse_rope_with_parser(
        parser: &mut Parser,
        rope: &Rope,
        old_tree: Option<&Tree>,
    ) -> (Option<Tree>, usize) {
        let len_bytes = rope.len_bytes();
        let mut bytes_read = 0usize;
        let mut callback = |byte_offset: usize, _position: Point| -> &[u8] {
            if byte_offset >= len_bytes {
                return &[];
            }
            let (chunks, mut chunk_byte_idx, _, _) = rope.chunks_at_byte(byte_offset);
            for chunk in chunks {
                let bytes = chunk.as_bytes();
                let end = chunk_byte_idx + bytes.len();
                if byte_offset < end {
                    let slice = &bytes[byte_offset - chunk_byte_idx..];
                    bytes_read += slice.len();
                    return slice;
                }
                chunk_byte_idx = end;
            }
            &[]
        };
        let tree = parser.parse_with_options(&mut callback, old_tree, None);
        (tree, bytes_read)
    }

    pub(crate) fn usable_line_len_chars(slice: RopeSlice<'_>) -> usize {
        let len = slice.len_chars();
        if len >= 2 && slice.char(len - 2) == '\r' && slice.char(len - 1) == '\n' {
            len - 2
        } else if len >= 1 && Self::is_line_break_char(slice.char(len - 1)) {
            len - 1
        } else {
            len
        }
    }

    pub(crate) fn is_word_char(ch: char) -> bool {
        ch.is_alphanumeric() || ch == '_'
    }

    pub(crate) fn is_line_break_char(ch: char) -> bool {
        matches!(
            ch,
            '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
        )
    }
}

pub fn normalize_line_endings(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

fn rope_point_at_byte(rope: &Rope, byte_idx: usize) -> Point {
    let clamped = byte_idx.min(rope.len_bytes());
    let row = rope.byte_to_line(clamped);
    let line_start_byte = rope.line_to_byte(row);
    Point::new(row, clamped - line_start_byte)
}

fn advance_point(mut pt: Point, bytes: &[u8]) -> Point {
    for &b in bytes {
        if b == b'\n' {
            pt.row += 1;
            pt.column = 0;
        } else {
            pt.column += 1;
        }
    }
    pt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_document_defaults() {
        let doc = Document::new();
        assert!(doc.is_empty());
        assert_eq!(doc.len_chars(), 0);
        assert_eq!(doc.len_lines(), 1);
        assert_eq!(doc.line_col(), (0, 0));
        assert_eq!(doc.cursor_char(), 0);
        assert_eq!(doc.file_name(), "untitled");
        assert_eq!(doc.path(), None);
        assert!(!doc.is_dirty());
        assert_eq!(doc.language(), Language::PlainText);
        assert!(doc.tree().is_none());
        assert_eq!(doc.parse_stats(), ParseStats::default());
        assert_eq!(doc.line_str(0), Some(String::new()));
        assert_eq!(doc.line_str(1), None);
    }

    #[test]
    fn insert_backspace_delete_and_dirty_flags() {
        let mut doc = Document::new();
        doc.insert_str("");
        assert!(!doc.is_dirty());
        doc.backspace();
        assert!(!doc.is_dirty());
        doc.delete();
        assert!(!doc.is_dirty());

        doc.insert_str("hello");
        assert!(doc.is_dirty());
        assert_eq!(doc.text(), "hello");
        assert_eq!(doc.line_col(), (0, 5));

        doc.move_left();
        doc.move_left();
        assert_eq!(doc.line_col(), (0, 3));
        doc.delete();
        assert_eq!(doc.text(), "helo");
        assert_eq!(doc.line_col(), (0, 3));

        doc.backspace();
        assert_eq!(doc.text(), "heo");
        assert_eq!(doc.line_col(), (0, 2));
    }

    #[test]
    fn utf8_multibyte_navigation_and_editing() {
        let mut doc = Document::from_text("aé🦀中\nb");
        assert_eq!(doc.line_len_chars(0), 4);
        assert_eq!(doc.line_str(0), Some("aé🦀中".to_string()));
        assert_eq!(doc.line_str(1), Some("b".to_string()));

        doc.move_right();
        doc.move_right();
        assert_eq!(doc.line_col(), (0, 2));
        doc.insert_str("✨");
        assert_eq!(doc.text(), "aé✨🦀中\nb");
        assert_eq!(doc.line_col(), (0, 3));

        doc.backspace();
        assert_eq!(doc.text(), "aé🦀中\nb");
        assert_eq!(doc.line_col(), (0, 2));

        doc.delete();
        assert_eq!(doc.text(), "aé中\nb");
        assert_eq!(doc.line_col(), (0, 2));
    }

    #[test]
    fn vertical_navigation_preserves_preferred_col() {
        let mut doc = Document::from_text("abcdefgh\nhi\n123456789");
        doc.set_cursor_line_col(0, 6);
        assert_eq!(doc.line_col(), (0, 6));

        doc.move_down();
        assert_eq!(doc.line_col(), (1, 2));

        doc.move_down();
        assert_eq!(doc.line_col(), (2, 6));

        doc.move_up();
        assert_eq!(doc.line_col(), (1, 2));

        doc.move_up();
        assert_eq!(doc.line_col(), (0, 6));

        // Horizontal movement clears preferred_col.
        doc.move_down();
        assert_eq!(doc.line_col(), (1, 2));
        doc.move_left();
        assert_eq!(doc.line_col(), (1, 1));
        doc.move_down();
        assert_eq!(doc.line_col(), (2, 1));
    }

    #[test]
    fn crlf_and_unicode_line_breaks() {
        let mut doc = Document::from_text("ab\r\ncd\u{2028}ef");
        assert_eq!(doc.len_lines(), 3);
        assert_eq!(doc.line_len_chars(0), 2);
        assert_eq!(doc.line_str(0).as_deref(), Some("ab"));
        assert_eq!(doc.line_len_chars(1), 2);
        assert_eq!(doc.line_str(1).as_deref(), Some("cd"));
        assert_eq!(doc.line_len_chars(2), 2);
        assert_eq!(doc.line_str(2).as_deref(), Some("ef"));

        // Move past end of line 0 across CRLF atomically.
        doc.set_cursor_line_col(0, 99);
        assert_eq!(doc.line_col(), (0, 2));
        doc.move_right();
        assert_eq!(doc.line_col(), (1, 0));
        doc.move_left();
        assert_eq!(doc.line_col(), (0, 2));

        // Delete CRLF atomically.
        doc.delete();
        assert_eq!(doc.text(), "abcd\u{2028}ef");
        assert_eq!(doc.len_lines(), 2);

        // Re-insert CRLF and backspace atomically from start of next line.
        doc.insert_str("\r\n");
        assert_eq!(doc.line_col(), (1, 0));
        doc.backspace();
        assert_eq!(doc.text(), "abcd\u{2028}ef");
        assert_eq!(doc.line_col(), (0, 2));

        // Editing operations that form CRLF around cursor never leave cursor between '\r' and '\n'.
        let mut cr_doc = Document::from_text("a\nb");
        cr_doc.set_cursor_line_col(0, 1);
        cr_doc.insert_str("\r");
        assert_eq!(cr_doc.text(), "a\r\nb");
        assert_eq!(cr_doc.cursor_char(), 3);
        assert_eq!(cr_doc.line_col(), (1, 0));

        let mut del_doc = Document::from_text("a\rX\nb");
        del_doc.set_cursor_line_col(1, 0);
        del_doc.delete();
        assert_eq!(del_doc.text(), "a\r\nb");
        assert_eq!(del_doc.cursor_char(), 3);
        assert_eq!(del_doc.line_col(), (1, 0));

        let mut bs_doc = Document::from_text("a\rX\nb");
        bs_doc.set_cursor_line_col(1, 1);
        bs_doc.backspace();
        assert_eq!(bs_doc.text(), "a\r\nb");
        assert_eq!(bs_doc.cursor_char(), 3);
        assert_eq!(bs_doc.line_col(), (1, 0));
    }

    #[test]
    fn open_save_and_save_as() {
        let temp_dir = std::env::temp_dir();
        let unique = std::process::id();
        let file_path = temp_dir.join(format!("lumen_core_test_{unique}.txt"));
        let save_as_path = temp_dir.join(format!("lumen_core_test_as_{unique}.txt"));

        let mut unnamed = Document::from_text("unsaved");
        let err = unnamed.save_file().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        unnamed.save_file_as(&save_as_path).unwrap();
        assert!(!unnamed.is_dirty());
        assert_eq!(
            unnamed.file_name(),
            save_as_path.file_name().unwrap().to_str().unwrap()
        );

        std::fs::write(&file_path, "line1\nline2").unwrap();
        let mut opened = Document::open_file(&file_path).unwrap();
        assert!(!opened.is_dirty());
        assert_eq!(opened.text(), "line1\nline2");
        opened.insert_str("!");
        assert!(opened.is_dirty());
        opened.save_file().unwrap();
        assert!(!opened.is_dirty());
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            "!line1\nline2"
        );

        let _ = std::fs::remove_file(&file_path);
        let _ = std::fs::remove_file(&save_as_path);
    }

    #[test]
    fn incremental_parsing_and_clone_semantics() {
        let mut large_src = String::new();
        for i in 0..500 {
            large_src.push_str(&format!("fn func_{i}(x: i32) -> i32 {{ x + {i} }}\n"));
        }
        let mut doc = Document::from_text_with_language(&large_src, Language::Rust);
        assert_eq!(doc.parse_stats().full_parses, 1);
        assert_eq!(doc.parse_stats().incremental_parses, 0);

        // No-ops do not trigger parses.
        doc.insert_str("");
        doc.backspace();
        assert_eq!(doc.parse_stats().incremental_parses, 0);

        // Edit near line 250 with multi-byte UTF-8 and CRLF.
        doc.set_cursor_line_col(250, 0);
        doc.insert_str("// café 🦀\r\n");
        assert_eq!(doc.parse_stats().full_parses, 1);
        assert_eq!(doc.parse_stats().incremental_parses, 1);
        assert!(doc.parse_stats().last_parse_bytes_read < doc.rope().len_bytes() / 2);

        let cloned = doc.clone();
        assert_eq!(cloned.text(), doc.text());
        assert_eq!(cloned.language(), Language::Rust);

        let fresh = Document::from_text_with_language(&doc.text(), Language::Rust);
        assert_eq!(
            doc.tree().unwrap().root_node().to_sexp(),
            fresh.tree().unwrap().root_node().to_sexp()
        );

        // Backspace & delete keep tree matching fresh parse.
        doc.backspace();
        doc.delete();
        let fresh2 = Document::from_text_with_language(&doc.text(), Language::Rust);
        assert_eq!(doc.parse_stats().full_parses, 1);
        assert_eq!(doc.parse_stats().incremental_parses, 3);
        assert_eq!(
            doc.tree().unwrap().root_node().to_sexp(),
            fresh2.tree().unwrap().root_node().to_sexp()
        );
    }
    #[test]
    fn apply_text_edit_range_uses_utf16_and_is_single_undo_transaction() {
        // Greek comment + emoji + identifier on line 1
        let mut doc =
            Document::from_text_with_language("// Ελληνικά 🦀\nlet x = foo;\n", Language::Rust);
        // "let x = " is 8 chars -> replace "foo" (UTF-16 cols 8..11) with "bar_baz"
        let meta = doc.apply_text_edit_range(1usize, 8u32, 1usize, 11u32, "bar_baz");
        assert_eq!(meta.start_char, doc.rope().line_to_char(1) + 8);
        assert_eq!(meta.end_char, doc.rope().line_to_char(1) + 11);
        assert_eq!(meta.inserted_chars, 7);
        assert_eq!(meta.cursor_after, meta.start_char + 7);
        assert_eq!(doc.text(), "// Ελληνικά 🦀\nlet x = bar_baz;\n");

        // UTF-16 range on the Greek/emoji line itself: after "// " (3) + "Ελληνικά" (8) + space (1)
        // = 12 UTF-16 units; emoji spans UTF-16 13..15.
        let line0 = doc.line_str(0).unwrap();
        let emoji_utf16_start = crate::char_col_to_utf16(&line0, 12);
        let emoji_utf16_end = crate::char_col_to_utf16(&line0, 13);
        assert_eq!(emoji_utf16_start, 12);
        assert_eq!(emoji_utf16_end, 14);
        let meta2 = doc.apply_text_edit_range(
            0usize,
            emoji_utf16_start as usize,
            0usize,
            emoji_utf16_end as usize,
            "X",
        );
        assert_eq!(meta2.inserted_chars, 1);
        assert_eq!(doc.text(), "// Ελληνικά X\nlet x = bar_baz;\n");

        // Incremental tree still matches fresh parse after edits.
        let fresh = Document::from_text_with_language(&doc.text(), Language::Rust);
        assert_eq!(
            doc.tree().unwrap().root_node().to_sexp(),
            fresh.tree().unwrap().root_node().to_sexp()
        );

        // Undo each accepted completion edit atomically.
        assert!(doc.undo());
        assert_eq!(doc.text(), "// Ελληνικά 🦀\nlet x = bar_baz;\n");
        assert!(doc.undo());
        assert_eq!(doc.text(), "// Ελληνικά 🦀\nlet x = foo;\n");
    }

    #[test]
    fn apply_batch_utf16_edits_reverse_order_overlap_and_single_undo() {
        let mut doc = Document::from_text_with_language(
            "// Ελληνικά 🦀\nlet foo = foo + 1;\n",
            Language::Rust,
        );
        // Replace both "foo" occurrences on line 1 with "bar" in reverse order validation.
        let edits = vec![
            crate::text_pos::Utf16TextEdit::new(1, 4, 1, 7, "bar"),
            crate::text_pos::Utf16TextEdit::new(1, 10, 1, 13, "bar"),
        ];
        let meta = doc.apply_batch_utf16_edits(edits).unwrap();
        assert_eq!(meta.edit_count, 2);
        assert_eq!(doc.text(), "// Ελληνικά 🦀\nlet bar = bar + 1;\n");
        let fresh = Document::from_text_with_language(&doc.text(), Language::Rust);
        assert_eq!(
            doc.tree().unwrap().root_node().to_sexp(),
            fresh.tree().unwrap().root_node().to_sexp()
        );
        assert!(doc.undo());
        assert_eq!(doc.text(), "// Ελληνικά 🦀\nlet foo = foo + 1;\n");

        // Overlapping edits reject with no mutation.
        let before = doc.text();
        let err = doc
            .apply_batch_utf16_edits(vec![
                crate::text_pos::Utf16TextEdit::new(1, 4, 1, 7, "x"),
                crate::text_pos::Utf16TextEdit::new(1, 6, 1, 9, "y"),
            ])
            .unwrap_err();
        assert!(err.contains("overlap"));
        assert_eq!(doc.text(), before);
    }

    #[test]
    fn multi_cursor_edit_backspace_delete_move_merge_and_undo_redo() {
        let mut doc = Document::from_text("foo bar foo");
        assert_eq!(doc.select_all_occurrences(10), 2);
        assert_eq!(doc.selections().len(), 2);
        doc.insert_str("X");
        assert_eq!(doc.text(), "X bar X");
        assert_eq!(doc.selections().len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.text(), "foo bar foo");
        assert_eq!(doc.selections().len(), 2);
        assert_eq!(doc.selections()[0], Selection::new(0, 3));
        assert!(doc.redo());
        assert_eq!(doc.text(), "X bar X");

        // Multi-cursor backspace/delete across carets and collision merging.
        let mut doc = Document::from_text("abXcdXef");
        doc.set_cursor_char(3, false);
        doc.add_cursor_at(6);
        doc.backspace();
        assert_eq!(doc.text(), "abcdef");
        assert_eq!(doc.selections().len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.text(), "abXcdXef");
        assert_eq!(doc.selections().len(), 2);

        let mut doc = Document::from_text("abXcdXef");
        doc.set_cursor_char(2, false);
        doc.add_cursor_at(5);
        doc.delete();
        assert_eq!(doc.text(), "abcdef");
        assert_eq!(doc.selections().len(), 2);

        // Colliding cursors merge cleanly.
        let mut doc = Document::from_text("abc");
        doc.set_cursor_char(1, false);
        doc.add_cursor_at(2);
        doc.delete();
        assert_eq!(doc.text(), "a");
        assert_eq!(doc.selections().len(), 1);

        // Multi-cursor vertical movement keeps preferred column per cursor.
        let mut doc = Document::from_text("abcdef\nhi\n123456");
        doc.set_cursor_line_col(0, 5);
        doc.add_cursor_vertical(1);
        assert_eq!(doc.selections().len(), 2);
        doc.move_down();
        assert_eq!(doc.selections().len(), 2);
        let positions: Vec<usize> = doc.selections().iter().map(|s| s.head).collect();
        // Cursor 1 moved from line1 col2 to line2 col2; primary/new cursor from line1? both clamp.
        assert!(positions.iter().all(|p| *p <= doc.len_chars()));
        doc.collapse_to_primary_cursor();
        assert_eq!(doc.selections().len(), 1);
        assert!(doc.selections()[0].is_empty());
    }

    #[test]
    fn multi_cursor_smart_paste_and_ctrl_d_wrap_and_cap() {
        let mut doc = Document::from_text("a\nb\nc");
        for (line, pos) in [(0, 0), (1, 2), (2, 4)] {
            if line == 0 {
                doc.set_cursor_char(pos, false);
            } else {
                doc.add_cursor_at(pos);
            }
        }
        assert_eq!(doc.selections().len(), 3);
        doc.paste_str("1\n2\n3\n");
        assert_eq!(doc.text(), "1a\n2b\n3c");
        assert!(doc.undo());
        assert_eq!(doc.text(), "a\nb\nc");
        assert_eq!(doc.selections().len(), 3);
        // Mismatched line count pastes full text at every cursor.
        doc.paste_str("X\nY");
        assert_eq!(doc.text(), "X\nYa\nX\nYb\nX\nYc");

        // Ctrl+D style: word init, next occurrence, wrap around, no duplicates.
        let mut doc = Document::from_text("one two one three one");
        doc.set_cursor_char(0, false);
        assert!(doc.select_next_occurrence());
        assert_eq!(doc.selected_text().as_deref(), Some("one"));
        assert!(doc.select_next_occurrence());
        assert!(doc.select_next_occurrence());
        assert_eq!(doc.selections().len(), 3);
        assert!(!doc.select_next_occurrence());

        // select_all_occurrences cap.
        let repeated = (0..300)
            .map(|i| format!("ab{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut big = Document::from_text(&repeated);
        big.set_cursor_char(0, false);
        assert!(big.select_next_occurrence());
        let selected = big.select_all_occurrences(500);
        assert!(selected <= 200);
        assert_eq!(big.selections().len(), selected);
    }

    #[test]
    fn multi_cursor_utf8_boundaries_and_pane_view_state_clamping() {
        let mut doc = Document::from_text("é🦀é🦀");
        // Select both "é" occurrences (char 0 and char 2).
        doc.set_cursor_char(0, false);
        let count = doc.select_all_occurrences(10);
        assert!(count >= 2);
        // Replace each occurrence with a multi-byte emoji safely.
        doc.insert_str("✨");
        assert!(doc.text().is_char_boundary(doc.text().len()));
        assert_eq!(doc.selections().len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.text(), "é🦀é🦀");

        // PaneViewState stores and restores multiple cursors, clamping safely.
        let mut view = crate::PaneViewState {
            scroll_y: 20.0,
            cursor: doc.cursor_char(),
            selection_anchor: doc.selection_anchor(),
            selections: doc.selections().to_vec(),
            primary_index: doc.primary_index(),
        };
        let mut short = Document::from_text("x");
        // Direct helper from PaneState via Document::set_selections_clamped.
        let clamped_sels = view
            .selections
            .iter()
            .map(|s| Selection::new(s.anchor.min(1), s.head.min(1)))
            .collect::<Vec<_>>();
        short.set_selections_clamped(&clamped_sels, view.primary_index);
        assert_eq!(short.selections().len(), 1);
        assert_eq!(short.cursor_char(), 1);
        view.selections.clear();
        view.primary_index = 0;
        let _ = view;
    }

    #[test]
    fn editor_format_config_defaults_and_sanitize() {
        let cfg = LumenConfig::default();
        assert!(!cfg.editor.format_on_save);
        assert_eq!(cfg.editor.format_timeout_ms, 1500);
        let parsed: LumenConfig = toml::from_str(default_config_toml()).unwrap();
        assert_eq!(parsed, cfg);
        let mut dirty = cfg.clone();
        dirty.editor.format_timeout_ms = 999_999;
        dirty.sanitize();
        assert_eq!(dirty.editor.format_timeout_ms, 60_000);
    }
}
