use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{resolve_config_path_with_env, write_atomic};
use crate::normalize_path;
use crate::trust::canonicalize_workspace_path;

pub const RECENT_WORKSPACES_FILENAME: &str = "recent_workspaces.json";
pub const DEFAULT_MAX_RECENT_WORKSPACES: usize = 50;
const RECENT_WORKSPACES_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentWorkspaceEntry {
    pub path: PathBuf,
    pub name: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub last_opened_unix_ms: u64,
}

impl RecentWorkspaceEntry {
    pub fn exists(&self) -> bool {
        self.path.is_dir()
    }

    pub fn is_missing(&self) -> bool {
        !self.exists()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RecentWorkspacesFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    entries: Vec<RecentWorkspaceEntry>,
}

pub fn resolve_recent_workspaces_path_with_env(
    is_windows: bool,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    let config_file = resolve_config_path_with_env(is_windows, xdg_config_home, home, appdata)?;
    Some(config_file.with_file_name(RECENT_WORKSPACES_FILENAME))
}

pub fn recent_workspaces_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    let appdata = std::env::var_os("APPDATA");
    resolve_recent_workspaces_path_with_env(
        cfg!(windows),
        xdg.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentWorkspacesStore {
    entries: Vec<RecentWorkspaceEntry>,
    max_unpinned: usize,
}

impl Default for RecentWorkspacesStore {
    fn default() -> Self {
        Self::new()
    }
}

impl RecentWorkspacesStore {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            max_unpinned: DEFAULT_MAX_RECENT_WORKSPACES,
        }
    }

    pub fn with_max_entries(max_unpinned: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_unpinned: max_unpinned.max(1),
        }
    }

    pub fn load() -> (Self, Option<String>) {
        let Some(path) = recent_workspaces_path() else {
            return (Self::new(), None);
        };
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> (Self, Option<String>) {
        let contents = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return (Self::new(), None);
            }
            Err(err) => {
                return (
                    Self::new(),
                    Some(format!(
                        "Failed to read recent workspaces store {}: {err}",
                        path.display()
                    )),
                );
            }
        };

        match serde_json::from_str::<RecentWorkspacesFile>(&contents) {
            Ok(file) => {
                let mut store = Self::new();
                for entry in file.entries {
                    if entry.path.as_os_str().is_empty() {
                        continue;
                    }
                    store.insert_loaded_entry(entry);
                }
                store.sort_and_trim();
                (store, None)
            }
            Err(err) => (
                Self::new(),
                Some(format!("Invalid {RECENT_WORKSPACES_FILENAME}: {err}")),
            ),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let path = recent_workspaces_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not resolve recent workspaces store path from environment",
            )
        })?;
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        let file = RecentWorkspacesFile {
            version: RECENT_WORKSPACES_SCHEMA_VERSION,
            entries: self.entries.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        write_atomic(path, json.as_bytes())
    }

    pub fn entries(&self) -> &[RecentWorkspaceEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn record_open(&mut self, path: &Path) {
        if path.as_os_str().is_empty() {
            return;
        }
        let canonical = resolve_store_path(path);
        let name = workspace_display_name(&canonical);
        let ts = self.next_timestamp_ms();

        if let Some(existing) = self.find_entry_mut(&canonical) {
            existing.path = canonical;
            existing.name = name;
            existing.last_opened_unix_ms = ts;
        } else {
            self.entries.push(RecentWorkspaceEntry {
                path: canonical,
                name,
                pinned: false,
                last_opened_unix_ms: ts,
            });
        }

        self.sort_and_trim();
    }

    pub fn toggle_pin(&mut self, path: &Path) -> Option<bool> {
        let resolved = resolve_store_path(path);
        let entry = self.find_entry_mut(&resolved)?;
        entry.pinned = !entry.pinned;
        let now_pinned = entry.pinned;
        self.sort_and_trim();
        Some(now_pinned)
    }

    pub fn set_pinned(&mut self, path: &Path, pinned: bool) -> bool {
        let resolved = resolve_store_path(path);
        let Some(entry) = self.find_entry_mut(&resolved) else {
            return false;
        };
        entry.pinned = pinned;
        self.sort_and_trim();
        true
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let resolved = resolve_store_path(path);
        let norm_target = normalize_path(&resolved);
        let before = self.entries.len();
        self.entries
            .retain(|e| e.path != resolved && normalize_path(&e.path) != norm_target);
        self.entries.len() != before
    }

    pub fn remove_at(&mut self, index: usize) -> Option<RecentWorkspaceEntry> {
        if index < self.entries.len() {
            Some(self.entries.remove(index))
        } else {
            None
        }
    }

    pub fn prune_missing(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(RecentWorkspaceEntry::exists);
        before - self.entries.len()
    }

    pub fn missing_entries(&self) -> Vec<&RecentWorkspaceEntry> {
        self.entries.iter().filter(|e| e.is_missing()).collect()
    }

    pub fn clear_unpinned(&mut self) {
        self.entries.retain(|e| e.pinned);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    fn insert_loaded_entry(&mut self, mut entry: RecentWorkspaceEntry) {
        let resolved = resolve_store_path(&entry.path);
        if entry.name.trim().is_empty() {
            entry.name = workspace_display_name(&resolved);
        }
        entry.path = resolved.clone();

        if let Some(existing) = self.find_entry_mut(&resolved) {
            existing.pinned |= entry.pinned;
            if entry.last_opened_unix_ms > existing.last_opened_unix_ms {
                existing.last_opened_unix_ms = entry.last_opened_unix_ms;
                existing.name = entry.name;
            }
        } else {
            self.entries.push(entry);
        }
    }

    fn find_entry_mut(&mut self, resolved: &Path) -> Option<&mut RecentWorkspaceEntry> {
        let norm = normalize_path(resolved);
        self.entries
            .iter_mut()
            .find(|e| e.path == resolved || normalize_path(&e.path) == norm)
    }

    fn next_timestamp_ms(&self) -> u64 {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1);
        let max_existing = self
            .entries
            .iter()
            .map(|e| e.last_opened_unix_ms)
            .max()
            .unwrap_or(0);
        now_ms.max(max_existing.saturating_add(1))
    }

    fn sort_and_trim(&mut self) {
        self.entries.sort_by(|a, b| {
            (!a.pinned)
                .cmp(&(!b.pinned))
                .then_with(|| b.last_opened_unix_ms.cmp(&a.last_opened_unix_ms))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.path.cmp(&b.path))
        });

        let mut unpinned_seen = 0usize;
        let max_unpinned = self.max_unpinned;
        self.entries.retain(|entry| {
            if entry.pinned {
                true
            } else {
                unpinned_seen += 1;
                unpinned_seen <= max_unpinned
            }
        });
    }
}

fn resolve_store_path(path: &Path) -> PathBuf {
    if path.exists() {
        canonicalize_workspace_path(path)
    } else {
        normalize_path(path)
    }
}

fn workspace_display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}
