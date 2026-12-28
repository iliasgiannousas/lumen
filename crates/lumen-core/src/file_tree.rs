use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use ignore::Match;
use ignore::gitignore::Gitignore;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::normalize_path;

const MAX_FILTER_SCAN_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitIgnoreMode {
    #[default]
    Hide,
    Dim,
    Show,
}

impl GitIgnoreMode {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dim" => Self::Dim,
            "show" => Self::Show,
            _ => Self::Hide,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hide => "hide",
            Self::Dim => "dim",
            Self::Show => "show",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hide => "Hide Ignored",
            Self::Dim => "Dim Ignored",
            Self::Show => "Show Ignored",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Hide => Self::Dim,
            Self::Dim => Self::Show,
            Self::Show => Self::Hide,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TreeRowMeta {
    pub is_ignored: bool,
    pub is_dotfile: bool,
}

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
    row_meta: Vec<TreeRowMeta>,
    selected_index: usize,
    scroll_offset: usize,
    gitignore_mode: GitIgnoreMode,
    show_dotfiles: bool,
    filter_query: String,
}

struct DirChild {
    path: PathBuf,
    name: String,
    name_lower: String,
    is_dir: bool,
    is_ignored: bool,
    is_dotfile: bool,
}

struct FilterNode {
    path: PathBuf,
    name: String,
    is_dir: bool,
    meta: TreeRowMeta,
    matched_self: bool,
    children: Vec<FilterNode>,
}

impl FileTree {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut tree = Self {
            root: root.into(),
            extra_roots: Vec::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            row_meta: Vec::new(),
            selected_index: 0,
            scroll_offset: 0,
            gitignore_mode: GitIgnoreMode::Hide,
            show_dotfiles: true,
            filter_query: String::new(),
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

    pub fn gitignore_mode(&self) -> GitIgnoreMode {
        self.gitignore_mode
    }

    pub fn set_gitignore_mode(&mut self, mode: GitIgnoreMode) {
        if self.gitignore_mode == mode {
            return;
        }
        let prev_selected = self.rows.get(self.selected_index).map(|r| r.path.clone());
        self.gitignore_mode = mode;
        self.rebuild_rows();
        self.restore_selection_or_clamp(prev_selected.as_deref());
    }

    pub fn cycle_gitignore_mode(&mut self) -> GitIgnoreMode {
        let next = self.gitignore_mode.next();
        self.set_gitignore_mode(next);
        next
    }

    pub fn show_dotfiles(&self) -> bool {
        self.show_dotfiles
    }

    pub fn set_show_dotfiles(&mut self, show: bool) {
        if self.show_dotfiles == show {
            return;
        }
        let prev_selected = self.rows.get(self.selected_index).map(|r| r.path.clone());
        self.show_dotfiles = show;
        self.rebuild_rows();
        self.restore_selection_or_clamp(prev_selected.as_deref());
    }

    pub fn toggle_dotfiles(&mut self) -> bool {
        let next = !self.show_dotfiles;
        self.set_show_dotfiles(next);
        next
    }

    pub fn filter_query(&self) -> &str {
        &self.filter_query
    }

    pub fn set_filter_query(&mut self, query: impl Into<String>) {
        let next = query.into();
        if self.filter_query == next {
            return;
        }
        let prev_selected = self.rows.get(self.selected_index).map(|r| r.path.clone());
        self.filter_query = next;
        self.rebuild_rows();
        self.restore_selection_or_clamp(prev_selected.as_deref());
    }

    pub fn clear_filter(&mut self) {
        if !self.filter_query.is_empty() {
            self.set_filter_query(String::new());
        }
    }

    pub fn row_meta(&self, idx: usize) -> Option<TreeRowMeta> {
        self.row_meta.get(idx).copied()
    }

    pub fn rows_meta(&self) -> &[TreeRowMeta] {
        &self.row_meta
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

    fn restore_selection_or_clamp(&mut self, prev_selected: Option<&Path>) {
        if let Some(prev) = prev_selected
            && let Some(pos) = self.rows.iter().position(|r| r.path == prev)
        {
            self.selected_index = pos;
        } else {
            self.clamp_selected();
        }
        self.clamp_scroll_bounds();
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
        self.row_meta.clear();

        let query = self.filter_query.trim().to_string();
        if !query.is_empty() {
            self.rebuild_filtered_rows(&query);
            return;
        }

        if self.extra_roots.is_empty() {
            let mut ignore_stack = Vec::new();
            self.read_dir_into_rows(&self.root.clone(), 0, &mut ignore_stack);
            return;
        }
        let roots: Vec<PathBuf> = std::iter::once(self.root.clone())
            .chain(self.extra_roots.iter().cloned())
            .collect();
        for root in roots {
            let name = root_display_name(&root);
            let is_dotfile = name.starts_with('.');
            let is_expanded = self.expanded.contains(&root);
            self.rows.push(TreeRow {
                path: root.clone(),
                name,
                depth: 0,
                is_dir: true,
                is_expanded,
            });
            self.row_meta.push(TreeRowMeta {
                is_ignored: false,
                is_dotfile,
            });
            if is_expanded {
                let mut ignore_stack = Vec::new();
                self.read_dir_into_rows(&root, 1, &mut ignore_stack);
            }
        }
    }

    fn rebuild_filtered_rows(&mut self, query: &str) {
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut haystack_buf = Vec::new();
        let mut visited_count = 0usize;

        if self.extra_roots.is_empty() {
            let root = self.root.clone();
            let mut ignore_stack = Vec::new();
            let nodes = self.collect_filtered_children(
                &root,
                &root,
                &mut ignore_stack,
                &pattern,
                &mut matcher,
                &mut haystack_buf,
                &mut visited_count,
            );
            self.emit_filter_nodes(&nodes, 0);
            return;
        }

        let roots: Vec<PathBuf> = std::iter::once(self.root.clone())
            .chain(self.extra_roots.iter().cloned())
            .collect();
        for root in roots {
            let name = root_display_name(&root);
            let is_dotfile = name.starts_with('.');
            let mut ignore_stack = Vec::new();
            let children = self.collect_filtered_children(
                &root,
                &root,
                &mut ignore_stack,
                &pattern,
                &mut matcher,
                &mut haystack_buf,
                &mut visited_count,
            );
            let hay = Utf32Str::new(&name, &mut haystack_buf);
            let matched_root = pattern.score(hay, &mut matcher).is_some();
            if matched_root || !children.is_empty() {
                self.rows.push(TreeRow {
                    path: root,
                    name,
                    depth: 0,
                    is_dir: true,
                    is_expanded: !children.is_empty(),
                });
                self.row_meta.push(TreeRowMeta {
                    is_ignored: false,
                    is_dotfile,
                });
                self.emit_filter_nodes(&children, 1);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_filtered_children(
        &self,
        root: &Path,
        dir: &Path,
        ignore_stack: &mut Vec<Gitignore>,
        pattern: &Pattern,
        matcher: &mut Matcher,
        haystack_buf: &mut Vec<char>,
        visited_count: &mut usize,
    ) -> Vec<FilterNode> {
        if *visited_count >= MAX_FILTER_SCAN_ENTRIES {
            return Vec::new();
        }
        let Ok(read_dir) = fs::read_dir(dir) else {
            return Vec::new();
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
            if *visited_count >= MAX_FILTER_SCAN_ENTRIES {
                break;
            }
            let Ok(entry) = entry_res else {
                continue;
            };
            let entry_path = entry.path();
            let ft = entry.file_type().ok();
            let is_symlink = ft.as_ref().is_some_and(fs::FileType::is_symlink);
            let is_dir = match ft {
                Some(t) if t.is_symlink() => entry_path.is_dir(),
                Some(t) => t.is_dir(),
                None => entry_path.is_dir(),
            };

            let name = entry.file_name().to_string_lossy().into_owned();
            if is_dir && matches!(name.as_str(), ".git" | "target" | "node_modules") {
                continue;
            }
            let is_dotfile = name.starts_with('.');
            if !self.show_dotfiles && is_dotfile {
                continue;
            }
            let ignored = is_ignored(&entry_path, is_dir, ignore_stack);
            if self.gitignore_mode == GitIgnoreMode::Hide
                && ignored
                && !(!is_dir && is_env_file(&name))
            {
                continue;
            }

            *visited_count += 1;

            let rel_str = entry_path
                .strip_prefix(root)
                .unwrap_or(&entry_path)
                .to_string_lossy()
                .replace('\\', "/");
            let hay = Utf32Str::new(&rel_str, haystack_buf);
            let matched_self = pattern.score(hay, matcher).is_some();

            let sub_children = if is_dir && !is_symlink {
                self.collect_filtered_children(
                    root,
                    &entry_path,
                    ignore_stack,
                    pattern,
                    matcher,
                    haystack_buf,
                    visited_count,
                )
            } else {
                Vec::new()
            };

            if matched_self || !sub_children.is_empty() {
                children.push(FilterNode {
                    path: entry_path,
                    name,
                    is_dir,
                    meta: TreeRowMeta {
                        is_ignored: ignored,
                        is_dotfile,
                    },
                    matched_self,
                    children: sub_children,
                });
            }
        }

        children.sort_by(|a, b| {
            (!a.is_dir)
                .cmp(&(!b.is_dir))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });

        if pushed_gitignore {
            ignore_stack.pop();
        }

        children
    }

    fn emit_filter_nodes(&mut self, nodes: &[FilterNode], depth: usize) {
        for node in nodes {
            if !node.matched_self && node.children.is_empty() {
                continue;
            }
            let is_expanded = node.is_dir && !node.children.is_empty();
            self.rows.push(TreeRow {
                path: node.path.clone(),
                name: node.name.clone(),
                depth,
                is_dir: node.is_dir,
                is_expanded,
            });
            self.row_meta.push(node.meta);
            if is_expanded {
                self.emit_filter_nodes(&node.children, depth + 1);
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
            let is_dotfile = name.starts_with('.');
            if !self.show_dotfiles && is_dotfile {
                continue;
            }
            let ignored = is_ignored(&entry_path, is_dir, ignore_stack);
            if self.gitignore_mode == GitIgnoreMode::Hide
                && ignored
                && !(!is_dir && is_env_file(&name))
            {
                continue;
            }

            let name_lower = name.to_lowercase();
            children.push(DirChild {
                path: entry_path,
                name,
                name_lower,
                is_dir,
                is_ignored: ignored,
                is_dotfile,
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
            self.row_meta.push(TreeRowMeta {
                is_ignored: child.is_ignored,
                is_dotfile: child.is_dotfile,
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

fn root_display_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root.to_string_lossy().into_owned())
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
