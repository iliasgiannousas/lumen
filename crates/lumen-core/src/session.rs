use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bookmarks::BookmarkStore;
use crate::config::write_atomic;
use crate::{Document, SplitAxis};

/// Current on-disk session schema. Bump when the format changes incompatibly.
pub const SESSION_SCHEMA_VERSION: u32 = 1;

/// Filename stored next to the `sessions/` directory recording the most recently opened workspace.
pub const LAST_WORKSPACE_FILENAME: &str = "last_workspace.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LastWorkspaceState {
    schema_version: u32,
    workspace_root: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedTerminalSplitAxis {
    Right,
    Down,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SavedTerminalNode {
    Leaf(usize),
    Split {
        axis: SavedTerminalSplitAxis,
        ratio: f32,
        first: Box<SavedTerminalNode>,
        second: Box<SavedTerminalNode>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTerminalSession {
    pub visible: bool,
    pub focused: bool,
    pub height: f32,
    pub fullscreen: bool,
    pub split_tree: Option<SavedTerminalNode>,
    pub focused_pane: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SavedWorkspacePane {
    Code(SavedPane),
    Terminal,
    Chooser {
        #[serde(default)]
        selected: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SavedWorkspaceNode {
    Leaf {
        id: usize,
        pane: SavedWorkspacePane,
    },
    Split {
        axis: SplitAxis,
        ratio: f32,
        first: Box<SavedWorkspaceNode>,
        second: Box<SavedWorkspaceNode>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SavedPanePins {
    pub pane_id: usize,
    #[serde(default)]
    pub tabs: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SavedFileBookmarks {
    pub path: PathBuf,
    #[serde(default)]
    pub lines: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub schema_version: u32,
    pub workspace_root: PathBuf,
    #[serde(default)]
    pub extra_roots: Vec<PathBuf>,
    pub layout: SavedLayout,
    pub sidebar_visible: bool,
    pub sidebar_width: Option<f32>,
    #[serde(default)]
    pub terminal: Option<SavedTerminalSession>,
    #[serde(default)]
    pub workspace_tree: Option<SavedWorkspaceNode>,
    #[serde(default)]
    pub focused_pane_id: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_tabs: Vec<SavedPanePins>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<SavedFileBookmarks>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SavedLayout {
    Single(SavedPane),
    Split {
        axis: SplitAxis,
        ratio: f32,
        panes: [SavedPane; 2],
        active_pane: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SavedPane {
    pub tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub views: Vec<SavedViewState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedViewState {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub scroll_y: f32,
}

impl SavedViewState {
    /// Clamps `(line, col)` and `scroll_y` to the current document bounds so external
    /// edits between runs never panic or drift after files shrink.
    pub fn clamped_to_document(&self, doc: &Document) -> Self {
        let max_line = doc.len_lines().saturating_sub(1);
        let line = self.line.min(max_line);
        let col = self.col.min(doc.line_len_chars(line));
        let scroll_y = if self.scroll_y.is_finite() && self.scroll_y > 0.0 {
            self.scroll_y
        } else {
            0.0
        };
        Self {
            path: self.path.clone(),
            line,
            col,
            scroll_y,
        }
    }

    /// Converts the saved 0-based `(line, col)` to a char index clamped to `doc`.
    pub fn clamped_char_index(&self, doc: &Document) -> usize {
        let clamped = self.clamped_to_document(doc);
        doc.rope().line_to_char(clamped.line) + clamped.col
    }
}

impl SessionState {
    pub fn new(
        workspace_root: PathBuf,
        layout: SavedLayout,
        sidebar_visible: bool,
        sidebar_width: Option<f32>,
    ) -> Self {
        Self {
            schema_version: SESSION_SCHEMA_VERSION,
            workspace_root,
            extra_roots: Vec::new(),
            layout,
            sidebar_visible,
            sidebar_width,
            terminal: None,
            workspace_tree: None,
            focused_pane_id: None,
            pinned_tabs: Vec::new(),
            bookmarks: Vec::new(),
        }
    }

    pub fn with_extra_roots(mut self, extra_roots: Vec<PathBuf>) -> Self {
        self.extra_roots = extra_roots;
        self
    }

    pub fn with_terminal(mut self, terminal: Option<SavedTerminalSession>) -> Self {
        self.terminal = terminal;
        self
    }

    pub fn with_workspace_tree(
        mut self,
        workspace_tree: Option<SavedWorkspaceNode>,
        focused_pane_id: Option<usize>,
    ) -> Self {
        self.workspace_tree = workspace_tree;
        self.focused_pane_id = focused_pane_id;
        self
    }

    pub fn with_pinned_tabs(mut self, pinned_tabs: Vec<SavedPanePins>) -> Self {
        self.pinned_tabs = pinned_tabs;
        self
    }

    pub fn with_bookmarks(mut self, store: &BookmarkStore) -> Self {
        self.bookmarks = store
            .files()
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(path, lines)| SavedFileBookmarks {
                path: path.clone(),
                lines: lines.to_vec(),
            })
            .collect();
        self
    }

    pub fn to_bookmark_store(&self) -> BookmarkStore {
        let mut store = BookmarkStore::new();
        for entry in &self.bookmarks {
            store.set_for_file(&entry.path, entry.lines.clone());
        }
        store
    }

    pub fn pinned_tabs_for_pane(&self, pane_id: usize) -> &[PathBuf] {
        self.pinned_tabs
            .iter()
            .find(|entry| entry.pane_id == pane_id)
            .map(|entry| entry.tabs.as_slice())
            .unwrap_or(&[])
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn workspace_hash(workspace_root: &Path) -> Option<u64> {
    let canonical = fs::canonicalize(workspace_root).ok()?;
    let mut key = canonical.to_string_lossy().into_owned();
    if cfg!(windows) {
        key = key.to_ascii_lowercase();
    }
    Some(fnv1a64(key.as_bytes()))
}

/// Resolves the OS state directory for session files.
pub fn resolve_session_dir_with_env(
    is_windows: bool,
    xdg_state_home: Option<&OsStr>,
    home: Option<&OsStr>,
    local_appdata: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    if is_windows {
        if let Some(local) = local_appdata.filter(|s| !s.is_empty()) {
            return Some(PathBuf::from(local).join("lumen").join("sessions"));
        }
        let roaming = appdata.filter(|s| !s.is_empty())?;
        return Some(PathBuf::from(roaming).join("lumen").join("sessions"));
    }

    if let Some(xdg) = xdg_state_home.filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(xdg).join("lumen").join("sessions"));
    }
    let home_dir = home.filter(|s| !s.is_empty())?;
    Some(
        PathBuf::from(home_dir)
            .join(".local")
            .join("state")
            .join("lumen")
            .join("sessions"),
    )
}

pub fn session_state_dir() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_STATE_HOME");
    let home = std::env::var_os("HOME");
    let local_appdata = std::env::var_os("LOCALAPPDATA");
    let appdata = std::env::var_os("APPDATA");
    resolve_session_dir_with_env(
        cfg!(windows),
        xdg.as_deref(),
        home.as_deref(),
        local_appdata.as_deref(),
        appdata.as_deref(),
    )
}

/// Deterministic per-workspace session path keyed by a 64-bit FNV-1a hash of the
/// canonicalized workspace root.
pub fn session_file_path(workspace_root: &Path) -> Option<PathBuf> {
    let hash = workspace_hash(workspace_root)?;
    let dir = session_state_dir()?;
    Some(dir.join(format!("{hash:016x}.json")))
}

pub fn load_session(workspace_root: &Path) -> Result<Option<SessionState>, String> {
    let Some(path) = session_file_path(workspace_root) else {
        return Ok(None);
    };
    load_session_from_path(&path)
}

pub fn load_session_from_path(path: &Path) -> Result<Option<SessionState>, String> {
    let contents = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!("Failed to read session {}: {err}", path.display()));
        }
    };

    let state: SessionState = serde_json::from_str(&contents)
        .map_err(|err| format!("Ignoring corrupt session file {}: {err}", path.display()))?;
    if state.schema_version != SESSION_SCHEMA_VERSION {
        return Err(format!(
            "Ignoring session {} with unsupported schema_version {} (expected {})",
            path.display(),
            state.schema_version,
            SESSION_SCHEMA_VERSION
        ));
    }
    Ok(Some(state))
}

pub fn save_session(state: &SessionState) -> Result<(), String> {
    let Some(path) = session_file_path(&state.workspace_root) else {
        return Err("Could not resolve session file path for workspace".to_string());
    };
    save_session_to_path(state, &path)
}

pub fn save_session_to_path(state: &SessionState, path: &Path) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| format!("Failed to serialize session: {err}"))?;
    write_atomic(path, &bytes).map_err(|err| format!("Failed to save session: {err}"))
}

pub fn delete_session(workspace_root: &Path) -> Result<(), String> {
    let Some(path) = session_file_path(workspace_root) else {
        return Ok(());
    };
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Failed to delete session {}: {err}",
            path.display()
        )),
    }
}

/// Resolves the OS state file path that records the most recently opened workspace folder.
pub fn last_workspace_path() -> Option<PathBuf> {
    let sessions_dir = session_state_dir()?;
    Some(sessions_dir.parent()?.join(LAST_WORKSPACE_FILENAME))
}

/// Persists `workspace_root` as the most recently opened workspace folder.
pub fn save_last_workspace(workspace_root: &Path) -> Result<(), String> {
    let Some(path) = last_workspace_path() else {
        return Err("Could not resolve last workspace file path".to_string());
    };
    save_last_workspace_to_path(workspace_root, &path)
}

pub fn save_last_workspace_to_path(workspace_root: &Path, path: &Path) -> Result<(), String> {
    let canonical = crate::trust::canonicalize_workspace_path(workspace_root);
    let state = LastWorkspaceState {
        schema_version: SESSION_SCHEMA_VERSION,
        workspace_root: canonical,
    };
    let bytes = serde_json::to_vec_pretty(&state)
        .map_err(|err| format!("Failed to serialize last workspace: {err}"))?;
    write_atomic(path, &bytes).map_err(|err| format!("Failed to save last workspace: {err}"))
}

/// Loads the most recently opened workspace folder if recorded and still a valid directory.
pub fn load_last_workspace() -> Option<PathBuf> {
    let path = last_workspace_path()?;
    load_last_workspace_from_path(&path)
}

pub fn load_last_workspace_from_path(path: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string(path).ok()?;
    let state: LastWorkspaceState = serde_json::from_str(&contents).ok()?;
    if state.schema_version != SESSION_SCHEMA_VERSION {
        return None;
    }
    if !state.workspace_root.is_dir() {
        return None;
    }
    Some(state.workspace_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state(root: &Path) -> SessionState {
        SessionState::new(
            root.to_path_buf(),
            SavedLayout::Split {
                axis: SplitAxis::Vertical,
                ratio: 0.4,
                panes: [
                    SavedPane {
                        tabs: vec![PathBuf::from("/tmp/a.php"), PathBuf::from("/tmp/b.py")],
                        active_tab: 1,
                        views: vec![SavedViewState {
                            path: PathBuf::from("/tmp/b.py"),
                            line: 12,
                            col: 3,
                            scroll_y: 240.0,
                        }],
                    },
                    SavedPane {
                        tabs: vec![PathBuf::from("/tmp/c.ts")],
                        active_tab: 0,
                        views: vec![SavedViewState {
                            path: PathBuf::from("/tmp/c.ts"),
                            line: 0,
                            col: 0,
                            scroll_y: 0.0,
                        }],
                    },
                ],
                active_pane: 1,
            },
            true,
            Some(280.0),
        )
    }

    #[test]
    fn json_round_trip_single_and_split_layouts() {
        let root = std::env::temp_dir();
        let dir = root.join(format!("lumen_session_core_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let split = sample_state(&dir);
        let path = dir.join("session.json");
        save_session_to_path(&split, &path).unwrap();
        assert_eq!(load_session_from_path(&path).unwrap(), Some(split.clone()));

        let single = SessionState::new(
            dir.clone(),
            SavedLayout::Single(SavedPane {
                tabs: vec![PathBuf::from("/tmp/one.rs")],
                active_tab: 0,
                views: vec![SavedViewState {
                    path: PathBuf::from("/tmp/one.rs"),
                    line: 2,
                    col: 1,
                    scroll_y: 10.0,
                }],
            }),
            false,
            None,
        );
        save_session_to_path(&single, &path).unwrap();
        assert_eq!(load_session_from_path(&path).unwrap(), Some(single));

        // Atomic save leaves no temp files behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_and_unknown_schema_return_safe_fallback() {
        let root = std::env::temp_dir();
        let dir = root.join(format!("lumen_session_bad_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.json");

        fs::write(&path, "{not valid json").unwrap();
        let err = load_session_from_path(&path).unwrap_err();
        assert!(err.contains("corrupt"), "err: {err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{not valid json");

        let mut future = sample_state(&dir);
        future.schema_version = 999;
        fs::write(&path, serde_json::to_string(&future).unwrap()).unwrap();
        let err = load_session_from_path(&path).unwrap_err();
        assert!(err.contains("schema_version"), "err: {err}");

        // Missing file is a clean Ok(None).
        let missing = dir.join("missing.json");
        assert_eq!(load_session_from_path(&missing).unwrap(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deterministic_hash_and_state_dir_resolution() {
        let root = std::env::temp_dir().join(format!("lumen_session_hash_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();

        let p1 = session_file_path(&root);
        let p2 = session_file_path(&root.join("sub").join(".."));
        assert!(p1.is_some());
        assert_eq!(p1, p2, "equivalent paths must hash to same session file");

        let linux_dir = resolve_session_dir_with_env(
            false,
            Some(OsStr::new("/tmp/xdg_state")),
            Some(OsStr::new("/tmp/home")),
            None,
            None,
        );
        assert_eq!(
            linux_dir,
            Some(PathBuf::from("/tmp/xdg_state/lumen/sessions"))
        );
        let fallback =
            resolve_session_dir_with_env(false, None, Some(OsStr::new("/tmp/home")), None, None);
        assert_eq!(
            fallback,
            Some(PathBuf::from("/tmp/home/.local/state/lumen/sessions"))
        );
        let win_local = resolve_session_dir_with_env(
            true,
            None,
            None,
            Some(OsStr::new("C:\\Local")),
            Some(OsStr::new("C:\\Roaming")),
        );
        assert_eq!(
            win_local,
            Some(PathBuf::from("C:\\Local").join("lumen").join("sessions"))
        );
        let win_fallback =
            resolve_session_dir_with_env(true, None, None, None, Some(OsStr::new("C:\\Roaming")));
        assert_eq!(
            win_fallback,
            Some(PathBuf::from("C:\\Roaming").join("lumen").join("sessions"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_view_state_clamps_after_document_shrinks() {
        let doc = Document::from_text("short\nab");
        let shrunk = SavedViewState {
            path: PathBuf::from("/tmp/shrink.rs"),
            line: 99,
            col: 40,
            scroll_y: f32::NAN,
        };
        let clamped = shrunk.clamped_to_document(&doc);
        assert_eq!(clamped.line, 1);
        assert_eq!(clamped.col, 2);
        assert_eq!(clamped.scroll_y, 0.0);
        assert_eq!(
            shrunk.clamped_char_index(&doc),
            doc.rope().line_to_char(1) + 2
        );

        let negative = SavedViewState {
            path: PathBuf::from("/tmp/shrink.rs"),
            line: 0,
            col: 0,
            scroll_y: -12.0,
        };
        assert_eq!(negative.clamped_to_document(&doc).scroll_y, 0.0);
    }

    #[test]
    fn last_workspace_round_trip_and_missing_or_corrupt_fallback() {
        let base = std::env::temp_dir().join(format!("lumen_last_ws_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let ws = base.join("my_project");
        fs::create_dir_all(&ws).unwrap();
        let file = base.join(LAST_WORKSPACE_FILENAME);

        assert_eq!(load_last_workspace_from_path(&file), None);

        save_last_workspace_to_path(&ws, &file).unwrap();
        let expected = fs::canonicalize(&ws).unwrap();
        assert_eq!(load_last_workspace_from_path(&file), Some(expected));

        // Corrupt JSON returns None.
        fs::write(&file, "{broken").unwrap();
        assert_eq!(load_last_workspace_from_path(&file), None);

        // Unsupported schema version returns None.
        let bad_schema = serde_json::json!({
            "schema_version": 999,
            "workspace_root": ws,
        });
        fs::write(&file, bad_schema.to_string()).unwrap();
        assert_eq!(load_last_workspace_from_path(&file), None);

        // Deleted workspace directory returns None.
        save_last_workspace_to_path(&ws, &file).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(load_last_workspace_from_path(&file), None);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn workspace_tree_round_trip_and_legacy_fallback() {
        let base = std::env::temp_dir().join(format!("lumen_ws_tree_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let path = base.join("session.json");

        let tree = SavedWorkspaceNode::Split {
            axis: SplitAxis::Vertical,
            ratio: 0.35,
            first: Box::new(SavedWorkspaceNode::Leaf {
                id: 1,
                pane: SavedWorkspacePane::Code(SavedPane {
                    tabs: vec![PathBuf::from("/tmp/a.rs")],
                    active_tab: 0,
                    views: Vec::new(),
                }),
            }),
            second: Box::new(SavedWorkspaceNode::Split {
                axis: SplitAxis::Horizontal,
                ratio: 0.6,
                first: Box::new(SavedWorkspaceNode::Leaf {
                    id: 2,
                    pane: SavedWorkspacePane::Terminal,
                }),
                second: Box::new(SavedWorkspaceNode::Leaf {
                    id: 3,
                    pane: SavedWorkspacePane::Chooser { selected: 1 },
                }),
            }),
        };

        let state = sample_state(&base).with_workspace_tree(Some(tree.clone()), Some(3));
        save_session_to_path(&state, &path).unwrap();
        let loaded = load_session_from_path(&path).unwrap().unwrap();
        assert_eq!(loaded.workspace_tree, Some(tree));
        assert_eq!(loaded.focused_pane_id, Some(3));

        // Legacy session JSON without workspace_tree / focused_pane_id deserializes cleanly.
        let mut legacy_val = serde_json::to_value(&state).unwrap();
        let obj = legacy_val.as_object_mut().unwrap();
        obj.remove("workspace_tree");
        obj.remove("focused_pane_id");
        fs::write(&path, serde_json::to_string(&legacy_val).unwrap()).unwrap();
        let legacy = load_session_from_path(&path).unwrap().unwrap();
        assert_eq!(legacy.workspace_tree, None);
        assert_eq!(legacy.focused_pane_id, None);

        let _ = fs::remove_dir_all(&base);
    }
}
