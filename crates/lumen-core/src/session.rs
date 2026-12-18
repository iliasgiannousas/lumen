use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::write_atomic;
use crate::{Document, SplitAxis};

/// Current on-disk session schema. Bump when the format changes incompatibly.
pub const SESSION_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub schema_version: u32,
    pub workspace_root: PathBuf,
    pub layout: SavedLayout,
    pub sidebar_visible: bool,
    pub sidebar_width: Option<f32>,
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
            layout,
            sidebar_visible,
            sidebar_width,
        }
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
            return Err(format!(
                "Failed to read session {}: {err}",
                path.display()
            ));
        }
    };

    let state: SessionState = serde_json::from_str(&contents).map_err(|err| {
        format!(
            "Ignoring corrupt session file {}: {err}",
            path.display()
        )
    })?;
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
        Err(err) => Err(format!("Failed to delete session {}: {err}", path.display())),
    }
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
        let fallback = resolve_session_dir_with_env(
            false,
            None,
            Some(OsStr::new("/tmp/home")),
            None,
            None,
        );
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
        let win_fallback = resolve_session_dir_with_env(
            true,
            None,
            None,
            None,
            Some(OsStr::new("C:\\Roaming")),
        );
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
        assert_eq!(shrunk.clamped_char_index(&doc), doc.rope().line_to_char(1) + 2);

        let negative = SavedViewState {
            path: PathBuf::from("/tmp/shrink.rs"),
            line: 0,
            col: 0,
            scroll_y: -12.0,
        };
        assert_eq!(negative.clamped_to_document(&doc).scroll_y, 0.0);
    }
}
