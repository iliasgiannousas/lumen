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

    pub fn total_info_count(&self) -> usize {
        self.by_path
            .values()
            .flatten()
            .filter(|d| d.severity == DiagnosticSeverity::Info)
            .count()
    }

    pub fn total_hint_count(&self) -> usize {
        self.by_path
            .values()
            .flatten()
            .filter(|d| d.severity == DiagnosticSeverity::Hint)
            .count()
    }

    pub fn severity_counts(&self) -> (usize, usize, usize, usize) {
        let mut errors = 0usize;
        let mut warnings = 0usize;
        let mut infos = 0usize;
        let mut hints = 0usize;
        for d in self.by_path.values().flatten() {
            match d.severity {
                DiagnosticSeverity::Error => errors += 1,
                DiagnosticSeverity::Warning => warnings += 1,
                DiagnosticSeverity::Info => infos += 1,
                DiagnosticSeverity::Hint => hints += 1,
            }
        }
        (errors, warnings, infos, hints)
    }

    pub fn file_count(&self) -> usize {
        self.by_path.len()
    }

    /// Returns all workspace diagnostics sorted deterministically by
    /// severity (Errors first), then path, line, and column.
    pub fn all_entries(&self) -> Vec<DiagnosticEntry> {
        let mut out = Vec::new();
        for (path, items) in &self.by_path {
            for item in items {
                out.push(DiagnosticEntry {
                    path: path.clone(),
                    item: item.clone(),
                });
            }
        }
        out.sort_by(|a, b| {
            a.item
                .severity
                .cmp(&b.item.severity)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.item.line.cmp(&b.item.line))
                .then_with(|| a.item.col_start.cmp(&b.item.col_start))
                .then_with(|| a.item.col_end.cmp(&b.item.col_end))
                .then_with(|| a.item.message.cmp(&b.item.message))
        });
        out
    }

    pub fn filter_entries(
        entries: &[DiagnosticEntry],
        severity: DiagnosticSeverityFilter,
        query: &str,
    ) -> Vec<usize> {
        let q = query.trim().to_ascii_lowercase();
        entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let sev_ok = match severity {
                    DiagnosticSeverityFilter::All => true,
                    DiagnosticSeverityFilter::Errors => {
                        entry.item.severity == DiagnosticSeverity::Error
                    }
                    DiagnosticSeverityFilter::Warnings => {
                        entry.item.severity == DiagnosticSeverity::Warning
                    }
                    DiagnosticSeverityFilter::InfoAndHints => matches!(
                        entry.item.severity,
                        DiagnosticSeverity::Info | DiagnosticSeverity::Hint
                    ),
                };
                if !sev_ok {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let msg_match = entry.item.message.to_ascii_lowercase().contains(&q);
                let path_match = entry
                    .path
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains(&q);
                msg_match || path_match
            })
            .map(|(idx, _)| idx)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticEntry {
    pub path: PathBuf,
    pub item: DiagnosticItem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiagnosticSeverityFilter {
    #[default]
    All,
    Errors,
    Warnings,
    InfoAndHints,
}
