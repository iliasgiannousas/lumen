use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::normalize_path;

/// Per-file sorted line bookmarks (0-based line indices).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BookmarkStore {
    files: BTreeMap<PathBuf, Vec<usize>>,
}

impl BookmarkStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn total_count(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }

    pub fn files(&self) -> impl Iterator<Item = (&PathBuf, &[usize])> {
        self.files.iter().map(|(p, lines)| (p, lines.as_slice()))
    }

    pub fn bookmarks_for(&self, path: &Path) -> &[usize] {
        let key = normalize_path(path);
        self.files.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn has_bookmark(&self, path: &Path, line: usize) -> bool {
        self.bookmarks_for(path).binary_search(&line).is_ok()
    }

    /// Toggles a bookmark on `line` in `path`. Returns `true` if added, `false` if removed.
    pub fn toggle(&mut self, path: &Path, line: usize) -> bool {
        let key = normalize_path(path);
        let lines = self.files.entry(key.clone()).or_default();
        match lines.binary_search(&line) {
            Ok(idx) => {
                lines.remove(idx);
                if lines.is_empty() {
                    self.files.remove(&key);
                }
                false
            }
            Err(idx) => {
                lines.insert(idx, line);
                true
            }
        }
    }

    /// Adds a bookmark on `line` in `path`. Returns `true` if newly inserted.
    pub fn add(&mut self, path: &Path, line: usize) -> bool {
        let key = normalize_path(path);
        let lines = self.files.entry(key).or_default();
        match lines.binary_search(&line) {
            Ok(_) => false,
            Err(idx) => {
                lines.insert(idx, line);
                true
            }
        }
    }

    /// Removes a bookmark on `line` in `path`. Returns `true` if it was present.
    pub fn remove(&mut self, path: &Path, line: usize) -> bool {
        let key = normalize_path(path);
        let Some(lines) = self.files.get_mut(&key) else {
            return false;
        };
        let Ok(idx) = lines.binary_search(&line) else {
            return false;
        };
        lines.remove(idx);
        if lines.is_empty() {
            self.files.remove(&key);
        }
        true
    }

    /// Replaces all bookmarks for `path` with the sorted, deduplicated `lines`.
    pub fn set_for_file(&mut self, path: &Path, mut lines: Vec<usize>) {
        let key = normalize_path(path);
        lines.sort_unstable();
        lines.dedup();
        if lines.is_empty() {
            self.files.remove(&key);
        } else {
            self.files.insert(key, lines);
        }
    }

    pub fn clear_file(&mut self, path: &Path) -> bool {
        let key = normalize_path(path);
        self.files.remove(&key).is_some()
    }

    pub fn clear_all(&mut self) {
        self.files.clear();
    }

    /// Updates bookmark line numbers when lines are inserted/removed in `path`.
    /// Lines at or after `edit_start_line + old_line_span` shift by `new_line_span - old_line_span`.
    /// Bookmarks inside a replaced/deleted multi-line span are clamped to `edit_start_line`.
    pub fn shift_on_edit(
        &mut self,
        path: &Path,
        edit_start_line: usize,
        old_line_span: usize,
        new_line_span: usize,
    ) {
        if old_line_span == new_line_span {
            return;
        }
        let key = normalize_path(path);
        let Some(lines) = self.files.get_mut(&key) else {
            return;
        };
        let old_end = edit_start_line.saturating_add(old_line_span);
        for line in lines.iter_mut() {
            if *line < edit_start_line {
                continue;
            }
            if *line >= old_end {
                if new_line_span >= old_line_span {
                    *line = line.saturating_add(new_line_span - old_line_span);
                } else {
                    *line = line.saturating_sub(old_line_span - new_line_span);
                }
            } else {
                // Inside replaced region: keep if within new span, else clamp to end of new span or start.
                let rel = *line - edit_start_line;
                if new_line_span == 0 {
                    *line = edit_start_line;
                } else if rel >= new_line_span {
                    *line = edit_start_line + new_line_span - 1;
                }
            }
        }
        lines.sort_unstable();
        lines.dedup();
    }

    /// Clamps bookmarks in `path` so none exceed `line_count.saturating_sub(1)`.
    /// If `line_count == 0`, clears bookmarks for `path`.
    pub fn clamp_to_line_count(&mut self, path: &Path, line_count: usize) {
        let key = normalize_path(path);
        if line_count == 0 {
            self.files.remove(&key);
            return;
        }
        let Some(lines) = self.files.get_mut(&key) else {
            return;
        };
        let max_line = line_count - 1;
        for line in lines.iter_mut() {
            if *line > max_line {
                *line = max_line;
            }
        }
        lines.sort_unstable();
        lines.dedup();
    }

    pub fn rename_path(&mut self, old_path: &Path, new_path: &Path) {
        let old_key = normalize_path(old_path);
        let new_key = normalize_path(new_path);
        if old_key == new_key {
            return;
        }
        if let Some(lines) = self.files.remove(&old_key) {
            let entry = self.files.entry(new_key).or_default();
            entry.extend(lines);
            entry.sort_unstable();
            entry.dedup();
        }
    }

    /// Returns the next bookmarked line strictly after `current_line` in `path`,
    /// wrapping around to the first bookmark in `path` if none follow.
    pub fn next_bookmark_in_file(&self, path: &Path, current_line: usize) -> Option<usize> {
        let lines = self.bookmarks_for(path);
        if lines.is_empty() {
            return None;
        }
        let idx = lines.partition_point(|&l| l <= current_line);
        if idx < lines.len() {
            Some(lines[idx])
        } else {
            Some(lines[0])
        }
    }

    /// Returns the previous bookmarked line strictly before `current_line` in `path`,
    /// wrapping around to the last bookmark in `path` if none precede.
    pub fn prev_bookmark_in_file(&self, path: &Path, current_line: usize) -> Option<usize> {
        let lines = self.bookmarks_for(path);
        if lines.is_empty() {
            return None;
        }
        let idx = lines.partition_point(|&l| l < current_line);
        if idx > 0 {
            Some(lines[idx - 1])
        } else {
            Some(*lines.last().expect("non-empty"))
        }
    }

    /// Cycles forward across all bookmarked files in the workspace starting from
    /// `(current_path, current_line)`.
    pub fn next_bookmark(
        &self,
        current_path: Option<&Path>,
        current_line: usize,
    ) -> Option<(PathBuf, usize)> {
        if self.files.is_empty() {
            return None;
        }
        let entries: Vec<(&PathBuf, &Vec<usize>)> = self
            .files
            .iter()
            .filter(|(_, lines)| !lines.is_empty())
            .collect();
        if entries.is_empty() {
            return None;
        }

        let Some(cur_raw) = current_path else {
            let (first_path, first_lines) = entries[0];
            return Some((first_path.clone(), first_lines[0]));
        };
        let cur = normalize_path(cur_raw);

        if let Ok(cur_file_idx) = entries.binary_search_by(|(p, _)| (*p).cmp(&cur)) {
            let (cur_path, cur_lines) = entries[cur_file_idx];
            let next_in_cur = cur_lines.partition_point(|&l| l <= current_line);
            if next_in_cur < cur_lines.len() {
                return Some((cur_path.clone(), cur_lines[next_in_cur]));
            }
            if entries.len() > 1 {
                let next_file_idx = (cur_file_idx + 1) % entries.len();
                let (next_path, next_lines) = entries[next_file_idx];
                return Some((next_path.clone(), next_lines[0]));
            }
            return Some((cur_path.clone(), cur_lines[0]));
        }

        // Current file has no bookmarks: pick the first file after `cur` lexicographically, or wrap.
        let file_idx = entries
            .partition_point(|(p, _)| *p < &cur)
            .min(entries.len());
        let chosen_idx = if file_idx < entries.len() {
            file_idx
        } else {
            0
        };
        let (path, lines) = entries[chosen_idx];
        Some((path.clone(), lines[0]))
    }

    /// Cycles backward across all bookmarked files in the workspace starting from
    /// `(current_path, current_line)`.
    pub fn prev_bookmark(
        &self,
        current_path: Option<&Path>,
        current_line: usize,
    ) -> Option<(PathBuf, usize)> {
        if self.files.is_empty() {
            return None;
        }
        let entries: Vec<(&PathBuf, &Vec<usize>)> = self
            .files
            .iter()
            .filter(|(_, lines)| !lines.is_empty())
            .collect();
        if entries.is_empty() {
            return None;
        }

        let Some(cur_raw) = current_path else {
            let (last_path, last_lines) = *entries.last().expect("non-empty");
            return Some((last_path.clone(), *last_lines.last().expect("non-empty")));
        };
        let cur = normalize_path(cur_raw);

        if let Ok(cur_file_idx) = entries.binary_search_by(|(p, _)| (*p).cmp(&cur)) {
            let (cur_path, cur_lines) = entries[cur_file_idx];
            let prev_in_cur = cur_lines.partition_point(|&l| l < current_line);
            if prev_in_cur > 0 {
                return Some((cur_path.clone(), cur_lines[prev_in_cur - 1]));
            }
            if entries.len() > 1 {
                let prev_file_idx = if cur_file_idx == 0 {
                    entries.len() - 1
                } else {
                    cur_file_idx - 1
                };
                let (prev_path, prev_lines) = entries[prev_file_idx];
                return Some((prev_path.clone(), *prev_lines.last().expect("non-empty")));
            }
            return Some((cur_path.clone(), *cur_lines.last().expect("non-empty")));
        }

        let file_idx = entries.partition_point(|(p, _)| *p < &cur);
        let chosen_idx = if file_idx > 0 {
            file_idx - 1
        } else {
            entries.len() - 1
        };
        let (path, lines) = entries[chosen_idx];
        Some((path.clone(), *lines.last().expect("non-empty")))
    }
}
