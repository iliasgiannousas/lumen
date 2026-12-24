use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use ignore::Match;
use ignore::gitignore::Gitignore;

use crate::normalize_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub is_expanded: bool,
}

#[derive(Debug)]
pub struct FileTree {
    root: PathBuf,
    extra_roots: Vec<PathBuf>,
    expanded: HashSet<PathBuf>,
    rows: Vec<TreeRow>,
    selected_index: usize,
    scroll_offset: usize,
}

struct DirChild {
    path: PathBuf,
    name: String,
    name_lower: String,
    is_dir: bool,
}

impl FileTree {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut tree = Self {
            root: root.into(),
            extra_roots: Vec::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected_index: 0,
            scroll_offset: 0,
        };
        tree.rebuild_rows();
        tree
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn extra_roots(&self) -> &[PathBuf] {
        &self.extra_roots
    }

    /// Adds an additional root folder to the workspace tree.
    /// Returns `true` if the folder was newly added.
    pub fn add_root(&mut self, path: impl Into<PathBuf>) -> bool {
        let path = path.into();
        if !path.is_dir() {
            return false;
        }
        let norm = normalize_path(&path);
        if normalize_path(&self.root) == norm
            || self.extra_roots.iter().any(|r| normalize_path(r) == norm)
        {
            return false;
        }
        let was_single_root = self.extra_roots.is_empty();
        self.extra_roots.push(path.clone());
        if was_single_root {
            self.expanded.insert(self.root.clone());
        }
        self.expanded.insert(path.clone());
        self.rebuild_rows();
        if let Some(pos) = self.rows.iter().position(|r| r.path == path) {
            self.selected_index = pos;
        }
        self.clamp_scroll_bounds();
        true
    }

    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn selected_row(&self) -> Option<&TreeRow> {
        self.rows.get(self.selected_index)
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn set_scroll_offset(&mut self, offset: usize) {
        if self.rows.is_empty() {
            self.scroll_offset = 0;
        } else {
            self.scroll_offset = offset.min(self.rows.len() - 1);
        }
    }

    pub fn clamp_scroll(&mut self, visible_rows: usize) {
        let max_scroll = if visible_rows == 0 {
            0
        } else {
            self.rows.len().saturating_sub(visible_rows)
        };
        self.scroll_offset = self.scroll_offset.min(max_scroll);
    }

    pub fn scroll_by(&mut self, delta: isize, visible_rows: usize) {
        if delta < 0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll_offset = self.scroll_offset.saturating_add(delta as usize);
        }
        self.clamp_scroll(visible_rows);
    }

    pub fn ensure_selected_visible(&mut self, visible_rows: usize) {
        if visible_rows == 0 || self.rows.is_empty() {
            self.clamp_scroll(visible_rows);
            return;
        }
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + visible_rows {
            self.scroll_offset = self.selected_index + 1 - visible_rows;
        }
        self.clamp_scroll(visible_rows);
    }

    pub fn select(&mut self, idx: usize) {
        if self.rows.is_empty() {
            self.selected_index = 0;
        } else {
            self.selected_index = idx.min(self.rows.len() - 1);
        }
    }

    pub fn toggle_expand(&mut self, idx: usize) -> bool {
        let Some(row) = self.rows.get(idx) else {
            return false;
        };
        if !row.is_dir {
            return false;
        }
        let path = row.path.clone();
        if !self.expanded.remove(&path) {
            self.expanded.insert(path.clone());
        }
        self.rebuild_rows();
        if let Some(pos) = self.rows.iter().position(|r| r.path == path) {
            self.selected_index = pos;
        } else {
            self.clamp_selected();
        }
        self.clamp_scroll_bounds();
        true
    }

    pub fn expand(&mut self, idx: usize) -> bool {
        let Some(row) = self.rows.get(idx) else {
            return false;
        };
        if !row.is_dir || row.is_expanded {
            return false;
        }
        let path = row.path.clone();
        self.expanded.insert(path.clone());
        self.rebuild_rows();
        if let Some(pos) = self.rows.iter().position(|r| r.path == path) {
            self.selected_index = pos;
        } else {
            self.clamp_selected();
        }
        self.clamp_scroll_bounds();
        true
    }

    pub fn collapse_or_parent(&mut self, idx: usize) -> bool {
        let Some(row) = self.rows.get(idx) else {
            return false;
        };
        if row.is_dir && row.is_expanded {
            let path = row.path.clone();
            self.expanded.remove(&path);
            self.rebuild_rows();
            if let Some(pos) = self.rows.iter().position(|r| r.path == path) {
                self.selected_index = pos;
            } else {
                self.clamp_selected();
            }
            self.clamp_scroll_bounds();
            return true;
        }
        if row.depth > 0 {
            let target_depth = row.depth - 1;
            if let Some(parent_idx) = (0..idx)
                .rev()
                .find(|&i| self.rows[i].depth == target_depth && self.rows[i].is_dir)
            {
                self.selected_index = parent_idx;
                return true;
            }
        }
        false
    }

    pub fn move_up(&mut self) -> bool {
        if self.rows.is_empty() || self.selected_index == 0 {
            return false;
        }
        self.selected_index -= 1;
        true
    }

    pub fn move_down(&mut self) -> bool {
        if self.rows.is_empty() || self.selected_index + 1 >= self.rows.len() {
            return false;
        }
        self.selected_index += 1;
        true
    }

    pub fn refresh(&mut self) {
        let prev_selected = self.rows.get(self.selected_index).map(|r| r.path.clone());
        self.expanded.retain(|p| p.is_dir());
        self.rebuild_rows();
        if let Some(prev) = prev_selected
            && let Some(pos) = self.rows.iter().position(|r| r.path == prev)
        {
            self.selected_index = pos;
        } else {
            self.clamp_selected();
        }
        self.clamp_scroll_bounds();
    }

    pub fn reveal_path(&mut self, target: &Path) -> bool {
        let norm_target = normalize_path(target);
        let mut matched_root: Option<PathBuf> = None;
        let all_roots = std::iter::once(&self.root).chain(self.extra_roots.iter());
        for root in all_roots {
            let norm_root = normalize_path(root);
            if norm_target.starts_with(&norm_root) {
                matched_root = Some(root.clone());
                break;
            }
        }
        let Some(root) = matched_root else {
            return false;
        };
        let norm_root = normalize_path(&root);
        let Ok(rel) = norm_target.strip_prefix(&norm_root) else {
            return false;
        };

        let parts: Vec<&OsStr> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s),
                _ => None,
            })
            .collect();
        if parts.is_empty() {
            if !self.extra_roots.is_empty()
                && let Some(pos) = self
                    .rows
                    .iter()
                    .position(|r| normalize_path(&r.path) == norm_target)
            {
                self.selected_index = pos;
                return true;
            }
            return false;
        }

        let mut cur = root;
        if !self.extra_roots.is_empty() {
            self.expanded.insert(cur.clone());
        }
        for part in &parts[..parts.len() - 1] {
            cur.push(part);
            self.expanded.insert(cur.clone());
        }
        let expected_target = cur.join(parts[parts.len() - 1]);

        self.refresh();

        if let Some(pos) = self
            .rows
            .iter()
            .position(|r| r.path == expected_target)
            .or_else(|| {
                self.rows
                    .iter()
                    .position(|r| normalize_path(&r.path) == norm_target)
            })
        {
            self.selected_index = pos;
            true
        } else {
            false
        }
    }

    fn clamp_selected(&mut self) {
        if self.rows.is_empty() {
            self.selected_index = 0;
        } else {
            self.selected_index = self.selected_index.min(self.rows.len() - 1);
        }
    }

    fn clamp_scroll_bounds(&mut self) {
        if self.rows.is_empty() {
            self.scroll_offset = 0;
        } else {
            self.scroll_offset = self.scroll_offset.min(self.rows.len() - 1);
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        if self.extra_roots.is_empty() {
            let mut ignore_stack = Vec::new();
            self.read_dir_into_rows(&self.root.clone(), 0, &mut ignore_stack);
            return;
        }
        let roots: Vec<PathBuf> = std::iter::once(self.root.clone())
            .chain(self.extra_roots.iter().cloned())
            .collect();
        for root in roots {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| root.to_string_lossy().into_owned());
            let is_expanded = self.expanded.contains(&root);
            self.rows.push(TreeRow {
                path: root.clone(),
                name,
                depth: 0,
                is_dir: true,
                is_expanded,
            });
            if is_expanded {
                let mut ignore_stack = Vec::new();
                self.read_dir_into_rows(&root, 1, &mut ignore_stack);
            }
        }
    }

    fn read_dir_into_rows(&mut self, dir: &Path, depth: usize, ignore_stack: &mut Vec<Gitignore>) {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };

        let mut pushed_gitignore = false;
        let gi_path = dir.join(".gitignore");
        if gi_path.is_file() {
            let (gi, _err) = Gitignore::new(&gi_path);
            ignore_stack.push(gi);
            pushed_gitignore = true;
        }

        let mut children = Vec::new();
        for entry_res in read_dir {
            let Ok(entry) = entry_res else {
                continue;
            };
            let entry_path = entry.path();
            let is_dir = match entry.file_type() {
                Ok(ft) if ft.is_symlink() => entry_path.is_dir(),
                Ok(ft) => ft.is_dir(),
                Err(_) => entry_path.is_dir(),
            };

            let name = entry.file_name().to_string_lossy().into_owned();
            if is_dir && matches!(name.as_str(), ".git" | "target" | "node_modules") {
                continue;
            }
            if !(!is_dir && is_env_file(&name)) && is_ignored(&entry_path, is_dir, ignore_stack) {
                continue;
            }

            let name_lower = name.to_lowercase();
            children.push(DirChild {
                path: entry_path,
                name,
                name_lower,
                is_dir,
            });
        }

        children.sort_by(|a, b| {
            (!a.is_dir)
                .cmp(&(!b.is_dir))
                .then_with(|| a.name_lower.cmp(&b.name_lower))
                .then_with(|| a.name.cmp(&b.name))
        });

        for child in children {
            let is_expanded = child.is_dir && self.expanded.contains(&child.path);
            let child_path = child.path.clone();
            self.rows.push(TreeRow {
                path: child.path,
                name: child.name,
                depth,
                is_dir: child.is_dir,
                is_expanded,
            });
            if is_expanded {
                self.read_dir_into_rows(&child_path, depth + 1, ignore_stack);
            }
        }

        if pushed_gitignore {
            ignore_stack.pop();
        }
    }
}

fn is_env_file(name: &str) -> bool {
    name == ".env" || name.starts_with(".env.")
}

fn is_ignored(entry_path: &Path, is_dir: bool, ignore_stack: &[Gitignore]) -> bool {
    for gi in ignore_stack.iter().rev() {
        match gi.matched_path_or_any_parents(entry_path, is_dir) {
            Match::Ignore(_) => return true,
            Match::Whitelist(_) => return false,
            Match::None => {}
        }
    }
    false
}
