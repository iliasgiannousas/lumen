use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitFileStatusKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitStatusBadge {
    pub code: char,
    pub kind: GitFileStatusKind,
}

pub const fn git_badge_for_status(kind: GitFileStatusKind) -> GitStatusBadge {
    match kind {
        GitFileStatusKind::Modified => GitStatusBadge { code: 'M', kind },
        GitFileStatusKind::Added => GitStatusBadge { code: 'A', kind },
        GitFileStatusKind::Deleted => GitStatusBadge { code: 'D', kind },
        GitFileStatusKind::Renamed => GitStatusBadge { code: 'R', kind },
        GitFileStatusKind::Untracked => GitStatusBadge { code: '?', kind },
        GitFileStatusKind::Conflicted => GitStatusBadge { code: '!', kind },
    }
}

pub fn detect_git_branch(start_dir: &Path) -> Option<String> {
    let abs = if start_dir.is_relative() {
        let cwd = std::env::current_dir().ok()?;
        cwd.join(start_dir)
    } else {
        start_dir.to_path_buf()
    };
    let cleaned = clean_lexical(&abs);

    let search_start = if cleaned.is_file() {
        cleaned.parent()?
    } else {
        cleaned.as_path()
    };

    for dir in search_start.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let head = std::fs::read_to_string(dot_git.join("HEAD")).ok()?;
            return parse_head_contents(&head);
        }
        if dot_git.is_file() {
            let gitdir_file = std::fs::read_to_string(&dot_git).ok()?;
            let gitdir_rel = gitdir_file
                .lines()
                .next()
                .and_then(|line| line.trim().strip_prefix("gitdir:"))
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let gitdir_path = Path::new(gitdir_rel);
            let resolved_gitdir = if gitdir_path.is_relative() {
                dir.join(gitdir_path)
            } else {
                gitdir_path.to_path_buf()
            };
            let head = std::fs::read_to_string(resolved_gitdir.join("HEAD")).ok()?;
            return parse_head_contents(&head);
        }
        if std::fs::symlink_metadata(&dot_git).is_ok() {
            return None;
        }
    }

    None
}

fn parse_head_contents(contents: &str) -> Option<String> {
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("ref:") {
        let reference = rest.trim();
        let branch = reference.strip_prefix("refs/heads/")?;
        if branch.is_empty() {
            return None;
        }
        return Some(branch.to_string());
    }
    if trimmed.len() >= 7 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(trimmed[..7].to_string());
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_head_variants() {
        assert_eq!(
            parse_head_contents("ref: refs/heads/main\n"),
            Some("main".to_string())
        );
        assert_eq!(
            parse_head_contents("ref: refs/heads/feat/milestone-4\r\n"),
            Some("feat/milestone-4".to_string())
        );
        assert_eq!(
            parse_head_contents("0123456789abcdef0123456789abcdef01234567\n"),
            Some("0123456".to_string())
        );
        assert_eq!(parse_head_contents("ref: refs/heads/\n"), None);
        assert_eq!(parse_head_contents("   \n"), None);
        assert_eq!(parse_head_contents("not-a-sha"), None);
    }

    #[test]
    fn detect_in_nested_and_gitdir_file() {
        let base = std::env::temp_dir().join(format!("lumen_git_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let nested = base.join("a/b/c");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::write(base.join(".git/HEAD"), "ref: refs/heads/feat/m4\n").unwrap();
        let file_in_nested = nested.join("file.rs");
        std::fs::write(&file_in_nested, "").unwrap();

        assert_eq!(
            detect_git_branch(&file_in_nested),
            Some("feat/m4".to_string())
        );

        // Test broken .git stops walk rather than climbing to outer repo.
        let inner = base.join("inner_broken");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::create_dir_all(inner.join(".git")).unwrap();
        assert_eq!(detect_git_branch(&inner), None);

        // Test .git file worktree pointer.
        let wt = base.join("wt");
        let wt_gitdir = base.join("actual_gitdir");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&wt_gitdir).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../actual_gitdir\n").unwrap();
        std::fs::write(
            wt_gitdir.join("HEAD"),
            "abcdef1234567890abcdef1234567890abcdef12\n",
        )
        .unwrap();
        assert_eq!(detect_git_branch(&wt), Some("abcdef1".to_string()));

        let _ = std::fs::remove_dir_all(&base);
    }
}
