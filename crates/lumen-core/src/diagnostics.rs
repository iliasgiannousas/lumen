use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticItem {
    /// 0-based line index.
    pub line: usize,
    /// 0-based Unicode scalar (`char`) column start on `line` (inclusive).
    pub col_start: usize,
    /// 0-based Unicode scalar (`char`) column end on `line` (exclusive; `usize::MAX` denotes end-of-line for multi-line diagnostics).
    pub col_end: usize,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

pub fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }

    let abs = if path.is_relative() {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    } else {
        path.to_path_buf()
    };

    let cleaned = clean_lexical(&abs);

    if let Ok(canonical) = std::fs::canonicalize(&cleaned) {
        return canonical;
    }

    // Canonicalize the deepest existing ancestor (if any) so symlinks in existing
    // parent directories (including cwd) match `std::fs::canonicalize` keys.
    let mut existing = cleaned.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while let Some(parent) = existing.parent() {
        if let Some(name) = existing.file_name() {
            tail.push(name.to_os_string());
        } else {
            break;
        }
        if let Ok(canonical_parent) = std::fs::canonicalize(parent) {
            let mut result = canonical_parent;
            for part in tail.iter().rev() {
                result.push(part);
            }
            return result;
        }
        existing = parent;
    }

    cleaned
}

fn clean_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut normal_depth = 0usize;
    let mut has_root_or_prefix = false;

    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str());
                has_root_or_prefix = true;
            }
            Component::RootDir => {
                out.push(Component::RootDir.as_os_str());
                has_root_or_prefix = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !has_root_or_prefix {
                    out.push(Component::ParentDir.as_os_str());
                }
            }
            Component::Normal(part) => {
                out.push(part);
                normal_depth += 1;
            }
        }
    }

    out
}

#[derive(Debug, Default, Clone)]
pub struct DiagnosticStore {
    by_path: HashMap<PathBuf, Vec<DiagnosticItem>>,
}

impl DiagnosticStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn replace_for_path(&mut self, path: &Path, mut items: Vec<DiagnosticItem>) {
        let key = normalize_path(path);
        if items.is_empty() {
            self.by_path.remove(&key);
            return;
        }
        items.sort_by(|a, b| {
            (a.line, a.severity, a.col_start, a.col_end).cmp(&(
                b.line,
                b.severity,
                b.col_start,
                b.col_end,
            ))
        });
        self.by_path.insert(key, items);
    }

    pub fn for_path(&self, path: &Path) -> &[DiagnosticItem] {
        let key = normalize_path(path);
        self.by_path.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn diagnostics_on_line(&self, path: &Path, line: usize) -> Vec<&DiagnosticItem> {
        let items = self.for_path(path);
        let start = items.partition_point(|d| d.line < line);
        items[start..]
            .iter()
            .take_while(|d| d.line == line)
            .collect()
    }

    pub fn first_on_line(&self, path: &Path, line: usize) -> Option<&DiagnosticItem> {
        let items = self.for_path(path);
        let idx = items.partition_point(|d| d.line < line);
        items.get(idx).filter(|d| d.line == line)
    }

    pub fn error_count_for_path(&self, path: &Path) -> usize {
        self.for_path(path)
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .count()
    }

    pub fn total_error_count(&self) -> usize {
        self.by_path
            .values()
            .flatten()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .count()
    }

    pub fn total_warning_count(&self) -> usize {
        self.by_path
            .values()
            .flatten()
            .filter(|d| d.severity == DiagnosticSeverity::Warning)
            .count()
    }

    pub fn clear_path(&mut self, path: &Path) {
        let key = normalize_path(path);
        self.by_path.remove(&key);
    }

    pub fn clear(&mut self) {
        self.by_path.clear();
    }
}
