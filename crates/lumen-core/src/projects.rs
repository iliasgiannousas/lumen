use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{resolve_config_path_with_env, write_atomic};
use crate::trust::canonicalize_workspace_path;

pub const PROJECTS_FILENAME: &str = "projects.json";
const PROJECTS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProject {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProjectsFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    projects: Vec<SavedProject>,
}

pub fn resolve_projects_path_with_env(
    is_windows: bool,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    let config_file = resolve_config_path_with_env(is_windows, xdg_config_home, home, appdata)?;
    Some(config_file.with_file_name(PROJECTS_FILENAME))
}

pub fn projects_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    let appdata = std::env::var_os("APPDATA");
    resolve_projects_path_with_env(
        cfg!(windows),
        xdg.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectStore {
    projects: Vec<SavedProject>,
}

impl ProjectStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load() -> (Self, Option<String>) {
        let Some(path) = projects_path() else {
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
                        "Failed to read projects store {}: {err}",
                        path.display()
                    )),
                );
            }
        };

        match serde_json::from_str::<ProjectsFile>(&contents) {
            Ok(file) => {
                let mut store = Self::new();
                for entry in file.projects {
                    let trimmed = entry.name.trim();
                    if !trimmed.is_empty() && !entry.path.as_os_str().is_empty() {
                        let _ = store.upsert(trimmed, &entry.path);
                    }
                }
                (store, None)
            }
            Err(err) => (
                Self::new(),
                Some(format!("Invalid {PROJECTS_FILENAME}: {err}")),
            ),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let path = projects_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not resolve projects store path from environment",
            )
        })?;
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        let file = ProjectsFile {
            version: PROJECTS_SCHEMA_VERSION,
            projects: self.projects.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        write_atomic(path, json.as_bytes())
    }

    pub fn projects(&self) -> &[SavedProject] {
        &self.projects
    }

    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
    }

    pub fn len(&self) -> usize {
        self.projects.len()
    }

    /// Saves or updates a project entry. Returns `Ok(index)` of the resulting entry
    /// after sorting by name (case-insensitive).
    pub fn upsert(&mut self, name: impl Into<String>, path: &Path) -> Result<usize, String> {
        let trimmed = name.into().trim().to_string();
        if trimmed.is_empty() {
            return Err("Project name cannot be empty".to_string());
        }
        let canonical = canonicalize_workspace_path(path);

        if let Some(existing) = self
            .projects
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&trimmed))
        {
            existing.name = trimmed.clone();
            existing.path = canonical;
        } else if let Some(existing) = self.projects.iter_mut().find(|p| p.path == canonical) {
            existing.name = trimmed.clone();
        } else {
            self.projects.push(SavedProject {
                name: trimmed.clone(),
                path: canonical,
            });
        }

        self.projects.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });

        let idx = self
            .projects
            .iter()
            .position(|p| p.name == trimmed)
            .unwrap_or(0);
        Ok(idx)
    }

    pub fn remove_at(&mut self, index: usize) -> Option<SavedProject> {
        if index < self.projects.len() {
            Some(self.projects.remove(index))
        } else {
            None
        }
    }

    pub fn find_by_path(&self, path: &Path) -> Option<&SavedProject> {
        let canonical = canonicalize_workspace_path(path);
        self.projects.iter().find(|p| p.path == canonical)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_missing_or_corrupt_fallback() {
        let base = std::env::temp_dir().join(format!("lumen_projects_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir_a = base.join("alpha");
        let dir_b = base.join("beta");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file = base.join(PROJECTS_FILENAME);

        let (empty, warn) = ProjectStore::load_from_path(&file);
        assert!(empty.is_empty());
        assert!(warn.is_none());

        let mut store = ProjectStore::new();
        assert!(store.upsert("   ", &dir_a).is_err());

        let idx_b = store.upsert("Beta", &dir_b).unwrap();
        assert_eq!(idx_b, 0);
        let idx_a = store.upsert("alpha", &dir_a).unwrap();
        assert_eq!(idx_a, 0); // sorted alphabetically case-insensitive

        assert_eq!(store.len(), 2);
        assert_eq!(store.projects()[0].name, "alpha");
        assert_eq!(store.projects()[1].name, "Beta");

        store.save_to_path(&file).unwrap();
        let (loaded, warn) = ProjectStore::load_from_path(&file);
        assert!(warn.is_none());
        assert_eq!(loaded, store);
        assert_eq!(
            loaded.find_by_path(&dir_a).map(|p| p.name.as_str()),
            Some("alpha")
        );

        // Upsert by same path renames the entry instead of duplicating.
        loaded_rename_check(loaded, &dir_a);

        // Corrupt JSON returns empty store with warning.
        fs::write(&file, "{broken json").unwrap();
        let (fallback, warn) = ProjectStore::load_from_path(&file);
        assert!(fallback.is_empty());
        assert!(warn.is_some());

        let _ = fs::remove_dir_all(&base);
    }

    fn loaded_rename_check(mut store: ProjectStore, dir_a: &Path) {
        let idx = store.upsert("Zeta", dir_a).unwrap();
        assert_eq!(store.len(), 2);
        assert_eq!(store.projects()[idx].name, "Zeta");
        assert_eq!(store.remove_at(0).map(|p| p.name), Some("Beta".to_string()));
        assert_eq!(store.len(), 1);
        assert!(store.remove_at(99).is_none());
    }
}
