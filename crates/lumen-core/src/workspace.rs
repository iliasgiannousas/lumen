use std::fmt;
use std::path::{Component, Path, PathBuf};

use ignore::WalkBuilder;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    pub path: PathBuf,
    pub relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: PathBuf,
    pub relative_path: String,
    pub score: u32,
}

pub struct WorkspaceIndex {
    root: PathBuf,
    files: Vec<IndexedFile>,
    scanned: bool,
    matcher: Matcher,
    haystack_buf: Vec<char>,
}

impl fmt::Debug for WorkspaceIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceIndex")
            .field("root", &self.root)
            .field("file_count", &self.files.len())
            .field("scanned", &self.scanned)
            .finish()
    }
}

impl WorkspaceIndex {
    /// Creates an index for `root` without scanning yet (lazy).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            files: Vec::new(),
            scanned: false,
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            haystack_buf: Vec::new(),
        }
    }

    /// Creates an index and scans immediately.
    pub fn scan(root: impl Into<PathBuf>) -> Self {
        let mut index = Self::new(root);
        index.ensure_scanned();
        index
    }

    /// Scans if not yet scanned; no-op if already scanned.
    pub fn ensure_scanned(&mut self) {
        if !self.scanned {
            self.rescan();
        }
    }

    /// Forces a fresh directory scan.
    pub fn rescan(&mut self) {
        self.files.clear();
        self.scanned = true;

        if !self.root.exists() {
            return;
        }

        let mut builder = WalkBuilder::new(&self.root);
        builder
            .require_git(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .ignore(true)
            .hidden(false)
            .filter_entry(|entry| {
                if entry.depth() > 0 && entry.file_type().is_some_and(|ft| ft.is_dir()) {
                    let name = entry.file_name();
                    if name == "target" || name == ".git" || name == "node_modules" {
                        return false;
                    }
                }
                true
            });

        for result in builder.build() {
            let Ok(entry) = result else {
                continue;
            };
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let full_path = entry.into_path();
            let rel = full_path.strip_prefix(&self.root).unwrap_or(&full_path);
            let relative_path = normalize_relative_path(rel, &full_path);
            self.files.push(IndexedFile {
                path: full_path,
                relative_path,
            });
        }

        self.files
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn files(&self) -> &[IndexedFile] {
        &self.files
    }

    /// Calls `ensure_scanned()` if needed, then returns up to `limit` ranked matches.
    /// Empty query: deterministic lexicographical order by `relative_path`, score 0.
    /// Non-empty query: `nucleo_matcher` path-mode scoring (`Config::DEFAULT.match_paths()`),
    /// sorted by `score DESC`, `relative_path.len() ASC`, `relative_path ASC`.
    pub fn search(&mut self, query: &str, limit: usize) -> Vec<SearchMatch> {
        self.ensure_scanned();
        if limit == 0 {
            return Vec::new();
        }

        if query.trim().is_empty() {
            return self
                .files
                .iter()
                .take(limit)
                .map(|file| SearchMatch {
                    path: file.path.clone(),
                    relative_path: file.relative_path.clone(),
                    score: 0,
                })
                .collect();
        }

        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut matches = Vec::new();

        for file in &self.files {
            let haystack = Utf32Str::new(&file.relative_path, &mut self.haystack_buf);
            if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                matches.push(SearchMatch {
                    path: file.path.clone(),
                    relative_path: file.relative_path.clone(),
                    score,
                });
            }
        }

        matches.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.relative_path.len().cmp(&b.relative_path.len()))
                .then_with(|| a.relative_path.cmp(&b.relative_path))
        });
        matches.truncate(limit);
        matches
    }
}

fn normalize_relative_path(rel: &Path, fallback: &Path) -> String {
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        fallback
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| fallback.to_string_lossy().replace('\\', "/"))
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("lumen_ws_{prefix}_{pid}_{id}"));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn skips_ignored_and_standard_excluded_dirs() {
        let dir = TempDirGuard::new("ignore");
        let root = &dir.path;
        fs::write(root.join(".gitignore"), "*.log\nbuild/\n").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("build")).unwrap();

        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("Cargo.toml"), "[package]").unwrap();
        fs::write(root.join("app.log"), "ignored").unwrap();
        fs::write(root.join("build/out.bin"), "ignored").unwrap();
        fs::write(root.join("target/debug/app"), "excluded").unwrap();
        fs::write(root.join(".git/objects/abc"), "excluded").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "excluded").unwrap();

        let mut index = WorkspaceIndex::new(root);
        assert_eq!(index.file_count(), 0); // lazy until scanned

        let results = index.search("", 20);
        let rels: Vec<&str> = results.iter().map(|m| m.relative_path.as_str()).collect();
        assert!(rels.contains(&"src/main.rs"));
        assert!(rels.contains(&"Cargo.toml"));
        assert!(!rels.iter().any(|p| p.ends_with(".log")));
        assert!(!rels.iter().any(|p| p.starts_with("build/")));
        assert!(!rels.iter().any(|p| p.starts_with("target/")));
        assert!(!rels.iter().any(|p| p.starts_with(".git/")));
        assert!(!rels.iter().any(|p| p.starts_with("node_modules/")));
    }

    #[test]
    fn fuzzy_ranking_prefers_closer_filename_matches() {
        let dir = TempDirGuard::new("rank");
        let root = &dir.path;
        fs::create_dir_all(root.join("src/deeply/nested")).unwrap();
        fs::write(root.join("src/main.rs"), "").unwrap();
        fs::write(root.join("src/deeply/nested/mod_a_in.rs"), "").unwrap();
        fs::write(root.join("Cargo.toml"), "").unwrap();

        let mut index = WorkspaceIndex::scan(root);
        let matches = index.search("main", 10);
        assert!(!matches.is_empty());
        assert_eq!(matches[0].relative_path, "src/main.rs");
    }
}
