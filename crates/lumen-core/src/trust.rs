use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{resolve_config_path_with_env, write_atomic};

pub const TRUSTED_WORKSPACES_FILENAME: &str = "trusted_workspaces.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TrustedWorkspacesFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    trusted_paths: BTreeSet<String>,
}

const TRUST_SCHEMA_VERSION: u32 = 1;

pub fn resolve_trusted_workspaces_path_with_env(
    is_windows: bool,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    let config_file = resolve_config_path_with_env(is_windows, xdg_config_home, home, appdata)?;
    Some(config_file.with_file_name(TRUSTED_WORKSPACES_FILENAME))
}

pub fn trusted_workspaces_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    let appdata = std::env::var_os("APPDATA");
    resolve_trusted_workspaces_path_with_env(
        cfg!(windows),
        xdg.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

pub fn canonicalize_workspace_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

fn path_to_key(path: &Path) -> String {
    canonicalize_workspace_path(path)
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustStore {
    trusted_paths: BTreeSet<String>,
}

impl TrustStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load() -> (Self, Option<String>) {
        let Some(path) = trusted_workspaces_path() else {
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
                        "Failed to read trust store {}: {err}",
                        path.display()
                    )),
                );
            }
        };

        match serde_json::from_str::<TrustedWorkspacesFile>(&contents) {
            Ok(file) => {
                let mut trusted_paths = BTreeSet::new();
                for entry in file.trusted_paths {
                    if !entry.trim().is_empty() {
                        trusted_paths.insert(entry);
                    }
                }
                (Self { trusted_paths }, None)
            }
            Err(err) => (
                Self::new(),
                Some(format!("Invalid {TRUSTED_WORKSPACES_FILENAME}: {err}")),
            ),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let path = trusted_workspaces_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not resolve trust store path from environment",
            )
        })?;
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        let file = TrustedWorkspacesFile {
            version: TRUST_SCHEMA_VERSION,
            trusted_paths: self.trusted_paths.clone(),
        };
        let json = serde_json::to_string_pretty(&file)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        write_atomic(path, json.as_bytes())
    }

    pub fn is_trusted(&self, workspace_root: &Path) -> bool {
        let key = path_to_key(workspace_root);
        self.trusted_paths.contains(&key)
    }

    pub fn trust(&mut self, workspace_root: &Path) -> bool {
        let key = path_to_key(workspace_root);
        self.trusted_paths.insert(key)
    }

    pub fn untrust(&mut self, workspace_root: &Path) -> bool {
        let key = path_to_key(workspace_root);
        self.trusted_paths.remove(&key)
    }

    pub fn list(&self) -> Vec<PathBuf> {
        self.trusted_paths.iter().map(PathBuf::from).collect()
    }
}
