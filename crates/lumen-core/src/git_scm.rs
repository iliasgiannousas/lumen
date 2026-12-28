use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;

use crate::git::GitFileStatusKind;
use crate::git_diff::{DiffHunk, build_hunk_patch_with_eol, hunk_has_mixed_context_cr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitStatusSection {
    Staged,
    Changes,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileEntry {
    pub path: String,
    pub orig_path: Option<String>,
    pub kind: GitFileStatusKind,
    pub index_status: char,
    pub worktree_status: char,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitStatusReport {
    pub repo_root: PathBuf,
    pub branch: Option<String>,
    pub head_oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub has_commits: bool,
    pub staged: Vec<GitFileEntry>,
    pub changes: Vec<GitFileEntry>,
    pub untracked: Vec<GitFileEntry>,
    pub conflicted: Vec<GitFileEntry>,
}

impl GitStatusReport {
    pub fn total_changes_count(&self) -> usize {
        self.staged.len() + self.changes.len() + self.untracked.len() + self.conflicted.len()
    }

    pub fn is_clean(&self) -> bool {
        self.total_changes_count() == 0
    }

    /// Maps repo-relative paths to a single highest-priority status kind for
    /// file-tree badge display (`Conflicted` > `Changes` > `Staged` > `Untracked`).
    pub fn badge_map(&self) -> HashMap<String, GitFileStatusKind> {
        let mut map = HashMap::new();
        for entry in &self.untracked {
            map.insert(entry.path.clone(), entry.kind);
        }
        for entry in &self.staged {
            map.insert(entry.path.clone(), entry.kind);
        }
        for entry in &self.changes {
            map.insert(entry.path.clone(), entry.kind);
        }
        for entry in &self.conflicted {
            map.insert(entry.path.clone(), GitFileStatusKind::Conflicted);
        }
        map
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranchInfo {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBlameLine {
    pub commit_hash: String,
    pub author: String,
    pub author_time: i64,
    pub summary: String,
    pub line_1based: usize,
    pub is_uncommitted: bool,
}

pub type GitBlameInfo = GitBlameLine;

#[derive(Debug)]
pub enum GitScmError {
    NotGitRepo,
    GitUnavailable,
    InvalidInput(String),
    CommandFailed { code: Option<i32>, stderr: String },
    Io(io::Error),
}

impl fmt::Display for GitScmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotGitRepo => write!(f, "not a git repository"),
            Self::GitUnavailable => write!(f, "git executable not found"),
            Self::InvalidInput(msg) => write!(f, "invalid git input: {msg}"),
            Self::CommandFailed { code, stderr } => {
                let code_str = code.map_or_else(|| "signal".to_string(), |c| c.to_string());
                let detail = stderr.trim();
                if detail.is_empty() {
                    write!(f, "git command failed (exit {code_str})")
                } else {
                    write!(f, "git command failed (exit {code_str}): {detail}")
                }
            }
            Self::Io(err) => write!(f, "git io error: {err}"),
        }
    }
}

impl std::error::Error for GitScmError {}

impl From<io::Error> for GitScmError {
    fn from(err: io::Error) -> Self {
        if err.kind() == io::ErrorKind::NotFound {
            Self::GitUnavailable
        } else {
            Self::Io(err)
        }
    }
}

pub type GitOpResult<T> = Result<T, GitScmError>;

/// Builds a `git` subprocess with `Stdio::null()`, `GIT_TERMINAL_PROMPT=0`,
/// and `CREATE_NO_WINDOW` (`0x0800_0000`) on Windows so credential or auth
/// prompts never hang or flash a console window.
pub fn git_command_in(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root);
    cmd.stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn validate_rel_path(rel_path: &str) -> GitOpResult<&str> {
    let trimmed = rel_path.trim_start_matches("./");
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(GitScmError::InvalidInput(
            "relative path cannot be empty or contain NUL".to_string(),
        ));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(GitScmError::InvalidInput(format!(
            "expected repository-relative path, got: {trimmed}"
        )));
    }
    for comp in path.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(GitScmError::InvalidInput(format!(
                    "path escapes repository root: {trimmed}"
                )));
            }
            Component::CurDir | Component::Normal(_) => {}
        }
    }
    Ok(trimmed)
}

fn validate_branch_name(branch: &str) -> GitOpResult<&str> {
    let trimmed = branch.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains('\0')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(GitScmError::InvalidInput(format!(
            "invalid branch name: {branch:?}"
        )));
    }
    Ok(trimmed)
}

fn run_git_bytes(repo_root: &Path, args: &[&str]) -> GitOpResult<Vec<u8>> {
    let out = git_command_in(repo_root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        if stderr.to_ascii_lowercase().contains("not a git repository") {
            return Err(GitScmError::NotGitRepo);
        }
        Err(GitScmError::CommandFailed {
            code: out.status.code(),
            stderr,
        })
    }
}

fn run_git_string(repo_root: &Path, args: &[&str]) -> GitOpResult<String> {
    let bytes = run_git_bytes(repo_root, args)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn discover_repo_root(path: &Path) -> GitOpResult<PathBuf> {
    let dir = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    if !dir.exists() {
        return Err(GitScmError::NotGitRepo);
    }
    let out = run_git_string(dir, &["rev-parse", "--show-toplevel"])?;
    let trimmed = out.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        Err(GitScmError::NotGitRepo)
    } else {
        Ok(PathBuf::from(trimmed))
    }
}

pub fn git_has_head_commit(repo_root: &Path) -> GitOpResult<bool> {
    let out = git_command_in(repo_root)
        .args(["rev-parse", "--verify", "HEAD"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(out.success())
}

fn git_head_oid(repo_root: &Path) -> Option<String> {
    let out = git_command_in(repo_root)
        .args(["rev-parse", "--short", "HEAD"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

pub fn git_status(repo_root: &Path) -> GitOpResult<GitStatusReport> {
    let bytes = run_git_bytes(repo_root, &["status", "--porcelain=v1", "-z", "-b"])?;
    let mut report = parse_porcelain_z_status(&bytes, repo_root);
    report.head_oid = git_head_oid(repo_root);
    report.has_commits = report.head_oid.is_some();
    Ok(report)
}

pub fn parse_porcelain_z_status(bytes: &[u8], repo_root: &Path) -> GitStatusReport {
    let mut report = GitStatusReport {
        repo_root: repo_root.to_path_buf(),
        ..Default::default()
    };

    let mut records = bytes.split(|&b| b == 0).peekable();
    while let Some(raw_rec) = records.next() {
        if raw_rec.is_empty() {
            continue;
        }
        let rec = String::from_utf8_lossy(raw_rec);
        if let Some(branch_header) = rec.strip_prefix("## ") {
            parse_branch_header(branch_header, &mut report);
            continue;
        }
        if raw_rec.len() < 4 || raw_rec[2] != b' ' {
            continue;
        }

        let x = raw_rec[0] as char;
        let y = raw_rec[1] as char;
        let path = String::from_utf8_lossy(&raw_rec[3..]).into_owned();
        let is_rename_or_copy = matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C');
        let orig_path = if is_rename_or_copy {
            records
                .next()
                .filter(|b| !b.is_empty())
                .map(|b| String::from_utf8_lossy(b).into_owned())
        } else {
            None
        };

        if x == '?' && y == '?' {
            report.untracked.push(GitFileEntry {
                path,
                orig_path: None,
                kind: GitFileStatusKind::Untracked,
                index_status: x,
                worktree_status: y,
                staged: false,
                unstaged: true,
            });
            continue;
        }

        if x == '!' && y == '!' {
            continue;
        }

        let is_conflicted = matches!((x, y), ('U', _) | (_, 'U') | ('D', 'D') | ('A', 'A'));
        if is_conflicted {
            report.conflicted.push(GitFileEntry {
                path,
                orig_path,
                kind: GitFileStatusKind::Conflicted,
                index_status: x,
                worktree_status: y,
                staged: false,
                unstaged: true,
            });
            continue;
        }

        let has_staged = x != ' ';
        let has_unstaged = y != ' ';

        if has_staged {
            let kind = match x {
                'A' | 'C' => GitFileStatusKind::Added,
                'D' => GitFileStatusKind::Deleted,
                'R' => GitFileStatusKind::Renamed,
                _ => GitFileStatusKind::Modified,
            };
            report.staged.push(GitFileEntry {
                path: path.clone(),
                orig_path: orig_path.clone(),
                kind,
                index_status: x,
                worktree_status: y,
                staged: true,
                unstaged: has_unstaged,
            });
        }

        if has_unstaged {
            let kind = match y {
                'A' => GitFileStatusKind::Added,
                'D' => GitFileStatusKind::Deleted,
                'R' => GitFileStatusKind::Renamed,
                _ => GitFileStatusKind::Modified,
            };
            report.changes.push(GitFileEntry {
                path,
                orig_path,
                kind,
                index_status: x,
                worktree_status: y,
                staged: has_staged,
                unstaged: true,
            });
        }
    }

    report
}

fn parse_branch_header(header: &str, report: &mut GitStatusReport) {
    let trimmed = header.trim();
    if let Some(rest) = trimmed
        .strip_prefix("No commits yet on ")
        .or_else(|| trimmed.strip_prefix("Initial commit on "))
    {
        report.branch = Some(rest.trim().to_string());
        report.has_commits = false;
        return;
    }
    if trimmed == "HEAD (no branch)" {
        report.branch = None;
        return;
    }

    let (branch_part, counts_part) = if let Some(idx) = trimmed.rfind(" [") {
        if trimmed.ends_with(']') {
            (&trimmed[..idx], Some(&trimmed[idx + 2..trimmed.len() - 1]))
        } else {
            (trimmed, None)
        }
    } else {
        (trimmed, None)
    };

    if let Some((local, upstream)) = branch_part.split_once("...") {
        report.branch = Some(local.trim().to_string());
        let up = upstream.trim();
        if !up.is_empty() {
            report.upstream = Some(up.to_string());
        }
    } else {
        report.branch = Some(branch_part.trim().to_string());
    }

    if let Some(counts) = counts_part {
        for part in counts.split(',') {
            let p = part.trim();
            if let Some(n) = p.strip_prefix("ahead ")
                && let Ok(val) = n.trim().parse::<usize>()
            {
                report.ahead = val;
            } else if let Some(n) = p.strip_prefix("behind ")
                && let Ok(val) = n.trim().parse::<usize>()
            {
                report.behind = val;
            }
        }
    }
}

pub fn git_show_head_content(repo_root: &Path, rel_path: &str) -> GitOpResult<Option<String>> {
    let clean = validate_rel_path(rel_path)?;
    let spec = format!("HEAD:{clean}");
    git_show_spec_text(repo_root, &spec)
}

pub fn git_show_index_content(repo_root: &Path, rel_path: &str) -> GitOpResult<Option<String>> {
    let clean = validate_rel_path(rel_path)?;
    let spec = format!(":{clean}");
    git_show_spec_text(repo_root, &spec)
}

fn git_show_spec_text(repo_root: &Path, spec: &str) -> GitOpResult<Option<String>> {
    let out = git_command_in(repo_root)
        .args(["show", spec])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if !out.status.success() {
        return Ok(None);
    }
    if out.stdout.contains(&0) {
        return Ok(None);
    }
    Ok(String::from_utf8(out.stdout).ok())
}

pub fn git_stage_file(repo_root: &Path, rel_path: &str) -> GitOpResult<()> {
    let clean = validate_rel_path(rel_path)?;
    run_git_bytes(repo_root, &["add", "--", clean])?;
    Ok(())
}

pub fn git_stage_all(repo_root: &Path) -> GitOpResult<()> {
    run_git_bytes(repo_root, &["add", "-A"])?;
    Ok(())
}

pub fn git_unstage_file(repo_root: &Path, rel_path: &str) -> GitOpResult<()> {
    let clean = validate_rel_path(rel_path)?;
    if git_has_head_commit(repo_root)? {
        run_git_bytes(repo_root, &["reset", "HEAD", "--", clean])?;
    } else {
        run_git_bytes(repo_root, &["rm", "--cached", "--", clean])?;
    }
    Ok(())
}

pub fn git_unstage_all(repo_root: &Path) -> GitOpResult<()> {
    if git_has_head_commit(repo_root)? {
        run_git_bytes(repo_root, &["reset", "HEAD"])?;
    } else {
        run_git_bytes(
            repo_root,
            &["rm", "-r", "--cached", "--ignore-unmatch", "."],
        )?;
    }
    Ok(())
}

pub fn git_discard_file(repo_root: &Path, rel_path: &str, is_untracked: bool) -> GitOpResult<()> {
    let clean = validate_rel_path(rel_path)?;
    if is_untracked {
        let abs = repo_root.join(clean);
        if let Ok(meta) = fs::symlink_metadata(&abs) {
            if meta.file_type().is_dir() {
                run_git_bytes(repo_root, &["clean", "-f", "-d", "--", clean])?;
            } else {
                fs::remove_file(&abs)?;
            }
        } else {
            run_git_bytes(repo_root, &["clean", "-f", "--", clean])?;
        }
        return Ok(());
    }

    run_git_bytes(repo_root, &["checkout", "--", clean])?;
    Ok(())
}

struct TempPatchFile {
    path: PathBuf,
}

impl TempPatchFile {
    fn create(contents: &str) -> io::Result<Self> {
        static PATCH_COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let (mut file, path) = loop {
            let seq = PATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = dir.join(format!(".lumen_hunk_{pid}_{seq}.patch"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => break (f, candidate),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        };
        file.write_all(contents.as_bytes())?;
        file.flush()?;
        Ok(Self { path })
    }
}

impl Drop for TempPatchFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn patch_has_zero_context_hunk(patch: &str) -> bool {
    let mut in_hunk = false;
    let mut saw_context = false;
    for line in patch.lines() {
        if line.starts_with("@@ ") {
            if in_hunk && !saw_context {
                return true;
            }
            in_hunk = true;
            saw_context = false;
        } else if in_hunk && line.starts_with(' ') {
            saw_context = true;
        }
    }
    in_hunk && !saw_context
}

pub fn git_apply_hunk_patch(
    repo_root: &Path,
    patch: &str,
    cached: bool,
    reverse: bool,
) -> GitOpResult<()> {
    if patch.trim().is_empty() {
        return Err(GitScmError::InvalidInput("empty patch".to_string()));
    }
    let tmp = TempPatchFile::create(patch)?;
    let patch_path_str = tmp.path.to_string_lossy().into_owned();

    let mut args = vec!["apply"];
    if cached {
        args.push("--cached");
    }
    if reverse {
        args.push("-R");
    }
    if patch_has_zero_context_hunk(patch) {
        args.push("--unidiff-zero");
    }
    args.push("--");
    args.push(&patch_path_str);

    run_git_bytes(repo_root, &args)?;
    Ok(())
}

fn apply_hunk_with_eol(
    repo_root: &Path,
    clean_path: &str,
    hunk: &DiffHunk,
    cached: bool,
    reverse: bool,
    prefer_new_context_eol: bool,
) -> GitOpResult<()> {
    let patch = build_hunk_patch_with_eol(clean_path, hunk, prefer_new_context_eol);
    match git_apply_hunk_patch(repo_root, &patch, cached, reverse) {
        Ok(()) => Ok(()),
        Err(GitScmError::CommandFailed { .. }) if hunk_has_mixed_context_cr(hunk) => {
            let fallback_patch =
                build_hunk_patch_with_eol(clean_path, hunk, !prefer_new_context_eol);
            git_apply_hunk_patch(repo_root, &fallback_patch, cached, reverse)
        }
        Err(err) => Err(err),
    }
}

pub fn git_stage_hunk(repo_root: &Path, rel_path: &str, hunk: &DiffHunk) -> GitOpResult<()> {
    let clean = validate_rel_path(rel_path)?;
    apply_hunk_with_eol(repo_root, clean, hunk, true, false, false)
}

pub fn git_unstage_hunk(repo_root: &Path, rel_path: &str, hunk: &DiffHunk) -> GitOpResult<()> {
    let clean = validate_rel_path(rel_path)?;
    apply_hunk_with_eol(repo_root, clean, hunk, true, true, false)
}

pub fn git_discard_hunk(repo_root: &Path, rel_path: &str, hunk: &DiffHunk) -> GitOpResult<()> {
    let clean = validate_rel_path(rel_path)?;
    apply_hunk_with_eol(repo_root, clean, hunk, false, true, true)
}

pub fn git_commit(repo_root: &Path, message: &str) -> GitOpResult<String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(GitScmError::InvalidInput(
            "commit message cannot be empty".to_string(),
        ));
    }
    run_git_string(repo_root, &["commit", "-m", trimmed])
}

pub fn git_list_branches(repo_root: &Path) -> GitOpResult<Vec<GitBranchInfo>> {
    let out = run_git_string(
        repo_root,
        &[
            "for-each-ref",
            "--format=%(HEAD)\t%(refname)\t%(refname:short)\t%(upstream:short)\t%(upstream:track)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let mut branches = Vec::new();
    for line in out.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut parts = line.splitn(5, '\t');
        let head_flag = parts.next().unwrap_or("");
        let full_ref = parts.next().unwrap_or("");
        let short_name = parts.next().unwrap_or("").trim();
        let upstream_raw = parts.next().unwrap_or("").trim();
        let track_raw = parts.next().unwrap_or("").trim();

        if short_name.is_empty() || short_name.ends_with("/HEAD") {
            continue;
        }

        let is_remote = full_ref.starts_with("refs/remotes/");
        let is_current = head_flag.trim() == "*";
        let upstream = if upstream_raw.is_empty() {
            None
        } else {
            Some(upstream_raw.to_string())
        };
        let (ahead, behind) = parse_upstream_track(track_raw);

        branches.push(GitBranchInfo {
            name: short_name.to_string(),
            is_current,
            is_remote,
            upstream,
            ahead,
            behind,
        });
    }
    Ok(branches)
}

fn parse_upstream_track(track: &str) -> (usize, usize) {
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    let mut ahead = 0usize;
    let mut behind = 0usize;
    for part in inner.split(',') {
        let p = part.trim();
        if let Some(n) = p.strip_prefix("ahead ")
            && let Ok(val) = n.trim().parse::<usize>()
        {
            ahead = val;
        } else if let Some(n) = p.strip_prefix("behind ")
            && let Ok(val) = n.trim().parse::<usize>()
        {
            behind = val;
        }
    }
    (ahead, behind)
}

pub fn git_checkout_branch(repo_root: &Path, branch: &str) -> GitOpResult<()> {
    let clean = validate_branch_name(branch)?;
    run_git_bytes(repo_root, &["checkout", clean])?;
    Ok(())
}

pub fn git_create_branch(repo_root: &Path, branch: &str) -> GitOpResult<()> {
    let clean = validate_branch_name(branch)?;
    run_git_bytes(repo_root, &["checkout", "-b", clean])?;
    Ok(())
}

pub fn git_pull(repo_root: &Path) -> GitOpResult<String> {
    run_git_string(repo_root, &["pull"])
}

pub fn git_push(repo_root: &Path) -> GitOpResult<String> {
    run_git_string(repo_root, &["push"])
}

pub fn fetch_git_blame_file(repo_root: &Path, rel_path: &str) -> GitOpResult<Vec<GitBlameLine>> {
    let clean = validate_rel_path(rel_path)?;
    let out = run_git_string(repo_root, &["blame", "--line-porcelain", "--", clean])?;
    Ok(parse_blame_porcelain(&out))
}

pub fn fetch_git_blame_line(
    repo_root: &Path,
    rel_path: &str,
    line_1based: usize,
) -> GitOpResult<Option<GitBlameLine>> {
    if line_1based == 0 {
        return Err(GitScmError::InvalidInput(
            "blame line number must be >= 1".to_string(),
        ));
    }
    let clean = validate_rel_path(rel_path)?;
    let range = format!("{line_1based},{line_1based}");
    let out = run_git_string(
        repo_root,
        &["blame", "--line-porcelain", "-L", &range, "--", clean],
    )?;
    Ok(parse_blame_porcelain(&out).into_iter().next())
}

fn parse_blame_header(raw_line: &str) -> Option<(&str, usize)> {
    let mut parts = raw_line.split_whitespace();
    let sha = parts.next()?;
    let orig = parts.next()?;
    let final_l = parts.next()?;
    let count = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if sha.len() < 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    orig.parse::<usize>().ok()?;
    let line_num = final_l.parse::<usize>().ok()?;
    if let Some(c) = count {
        c.parse::<usize>().ok()?;
    }
    Some((sha, line_num))
}

pub fn parse_blame_porcelain(output: &str) -> Vec<GitBlameLine> {
    let mut lines_out = Vec::new();
    let mut current_hash = String::new();
    let mut current_line_1based = 0usize;
    let mut current_author = String::new();
    let mut current_time = 0i64;
    let mut current_summary = String::new();
    let mut in_entry = false;

    for raw_line in output.lines() {
        if raw_line.starts_with('\t') {
            if in_entry {
                let is_uncommitted =
                    !current_hash.is_empty() && current_hash.bytes().all(|b| b == b'0');
                lines_out.push(GitBlameLine {
                    commit_hash: current_hash.clone(),
                    author: current_author.clone(),
                    author_time: current_time,
                    summary: current_summary.clone(),
                    line_1based: current_line_1based,
                    is_uncommitted,
                });
                in_entry = false;
            }
            continue;
        }

        if let Some((sha, line_num)) = parse_blame_header(raw_line) {
            current_hash = sha.to_string();
            current_line_1based = line_num;
            current_author.clear();
            current_time = 0;
            current_summary.clear();
            in_entry = true;
            continue;
        }

        if !in_entry {
            continue;
        }

        if let Some(author) = raw_line.strip_prefix("author ") {
            current_author = author.to_string();
        } else if let Some(ts) = raw_line.strip_prefix("author-time ") {
            if let Ok(parsed) = ts.trim().parse::<i64>() {
                current_time = parsed;
            }
        } else if let Some(summary) = raw_line.strip_prefix("summary ") {
            current_summary = summary.to_string();
        }
    }

    lines_out
}

pub fn format_blame_annotation(blame: &GitBlameLine, now_unix_secs: i64) -> String {
    if blame.is_uncommitted {
        return "You, Uncommitted changes".to_string();
    }
    let rel_time = format_relative_time(blame.author_time, now_unix_secs);
    let author = if blame.author.is_empty() {
        "Unknown"
    } else {
        blame.author.as_str()
    };
    if blame.summary.is_empty() {
        format!("{author}, {rel_time}")
    } else {
        format!("{author}, {rel_time} • {}", blame.summary)
    }
}

fn format_relative_time(unix_secs: i64, now_unix_secs: i64) -> String {
    let diff = now_unix_secs.saturating_sub(unix_secs);
    if diff < 60 {
        return "just now".to_string();
    }
    let mins = diff / 60;
    if mins < 60 {
        return if mins == 1 {
            "1 minute ago".to_string()
        } else {
            format!("{mins} minutes ago")
        };
    }
    let hours = mins / 60;
    if hours < 24 {
        return if hours == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{hours} hours ago")
        };
    }
    let days = hours / 24;
    if days < 30 {
        return if days == 1 {
            "1 day ago".to_string()
        } else {
            format!("{days} days ago")
        };
    }
    let months = days / 30;
    if months < 12 {
        return if months == 1 {
            "1 month ago".to_string()
        } else {
            format!("{months} months ago")
        };
    }
    let years = days / 365;
    if years <= 1 {
        "1 year ago".to_string()
    } else {
        format!("{years} years ago")
    }
}

#[derive(Debug, Clone)]
pub enum GitTask {
    RefreshStatus {
        repo_root: PathBuf,
    },
    StageFile {
        repo_root: PathBuf,
        rel_path: String,
    },
    StageAll {
        repo_root: PathBuf,
    },
    UnstageFile {
        repo_root: PathBuf,
        rel_path: String,
    },
    UnstageAll {
        repo_root: PathBuf,
    },
    DiscardFile {
        repo_root: PathBuf,
        rel_path: String,
        is_untracked: bool,
    },
    StageHunk {
        repo_root: PathBuf,
        rel_path: String,
        hunk: DiffHunk,
    },
    UnstageHunk {
        repo_root: PathBuf,
        rel_path: String,
        hunk: DiffHunk,
    },
    DiscardHunk {
        repo_root: PathBuf,
        rel_path: String,
        hunk: DiffHunk,
    },
    Commit {
        repo_root: PathBuf,
        message: String,
    },
    ListBranches {
        repo_root: PathBuf,
    },
    CheckoutBranch {
        repo_root: PathBuf,
        branch: String,
    },
    CreateBranch {
        repo_root: PathBuf,
        branch: String,
    },
    Pull {
        repo_root: PathBuf,
    },
    Push {
        repo_root: PathBuf,
    },
    BlameLine {
        repo_root: PathBuf,
        rel_path: String,
        line_1based: usize,
    },
}

#[derive(Debug)]
pub enum GitTaskResult {
    Status(GitOpResult<GitStatusReport>),
    Action {
        message: GitOpResult<String>,
        status: Option<GitStatusReport>,
    },
    Branches(GitOpResult<Vec<GitBranchInfo>>),
    BlameLine {
        rel_path: String,
        line_1based: usize,
        result: GitOpResult<Option<GitBlameLine>>,
    },
}

pub fn execute_git_task(task: GitTask) -> GitTaskResult {
    match task {
        GitTask::RefreshStatus { repo_root } => GitTaskResult::Status(git_status(&repo_root)),
        GitTask::StageFile {
            repo_root,
            rel_path,
        } => {
            let res = git_stage_file(&repo_root, &rel_path).map(|()| format!("Staged {rel_path}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::StageAll { repo_root } => {
            let res = git_stage_all(&repo_root).map(|()| "Staged all changes".to_string());
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::UnstageFile {
            repo_root,
            rel_path,
        } => {
            let res =
                git_unstage_file(&repo_root, &rel_path).map(|()| format!("Unstaged {rel_path}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::UnstageAll { repo_root } => {
            let res = git_unstage_all(&repo_root).map(|()| "Unstaged all changes".to_string());
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::DiscardFile {
            repo_root,
            rel_path,
            is_untracked,
        } => {
            let res = git_discard_file(&repo_root, &rel_path, is_untracked)
                .map(|()| format!("Discarded {rel_path}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::StageHunk {
            repo_root,
            rel_path,
            hunk,
        } => {
            let res = git_stage_hunk(&repo_root, &rel_path, &hunk)
                .map(|()| format!("Staged hunk in {rel_path}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::UnstageHunk {
            repo_root,
            rel_path,
            hunk,
        } => {
            let res = git_unstage_hunk(&repo_root, &rel_path, &hunk)
                .map(|()| format!("Unstaged hunk in {rel_path}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::DiscardHunk {
            repo_root,
            rel_path,
            hunk,
        } => {
            let res = git_discard_hunk(&repo_root, &rel_path, &hunk)
                .map(|()| format!("Discarded hunk in {rel_path}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::Commit { repo_root, message } => {
            let res = git_commit(&repo_root, &message).map(|_| "Committed changes".to_string());
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::ListBranches { repo_root } => {
            GitTaskResult::Branches(git_list_branches(&repo_root))
        }
        GitTask::CheckoutBranch { repo_root, branch } => {
            let res =
                git_checkout_branch(&repo_root, &branch).map(|()| format!("Switched to {branch}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::CreateBranch { repo_root, branch } => {
            let res = git_create_branch(&repo_root, &branch)
                .map(|()| format!("Created and switched to {branch}"));
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::Pull { repo_root } => {
            let res = git_pull(&repo_root);
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::Push { repo_root } => {
            let res = git_push(&repo_root);
            let status = git_status(&repo_root).ok();
            GitTaskResult::Action {
                message: res,
                status,
            }
        }
        GitTask::BlameLine {
            repo_root,
            rel_path,
            line_1based,
        } => {
            let result = fetch_git_blame_line(&repo_root, &rel_path, line_1based);
            GitTaskResult::BlameLine {
                rel_path,
                line_1based,
                result,
            }
        }
    }
}

type GitTaskCallback = Box<dyn FnOnce(u64, GitTaskResult) + Send + 'static>;

struct WorkerRequest {
    id: u64,
    task: GitTask,
    on_done: GitTaskCallback,
}

pub struct GitWorker {
    tx: Option<Sender<WorkerRequest>>,
    done_rx: std::sync::Mutex<Option<mpsc::Receiver<()>>>,
    join_handle: Option<JoinHandle<()>>,
    next_id: AtomicU64,
}

impl Default for GitWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl GitWorker {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<WorkerRequest>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let join_handle = std::thread::Builder::new()
            .name("lumen-git-scm".to_string())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    let result = execute_git_task(req.task);
                    (req.on_done)(req.id, result);
                }
                let _ = done_tx.send(());
            })
            .ok();
        Self {
            tx: Some(tx),
            done_rx: std::sync::Mutex::new(Some(done_rx)),
            join_handle,
            next_id: AtomicU64::new(1),
        }
    }

    pub fn submit<F>(&self, task: GitTask, on_done: F) -> Option<u64>
    where
        F: FnOnce(u64, GitTaskResult) + Send + 'static,
    {
        let tx = self.tx.as_ref()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        tx.send(WorkerRequest {
            id,
            task,
            on_done: Box::new(on_done),
        })
        .ok()?;
        Some(id)
    }
}

impl Drop for GitWorker {
    fn drop(&mut self) {
        self.tx.take();
        let done_rx = self.done_rx.lock().ok().and_then(|mut g| g.take());
        if let Some(done_rx) = done_rx {
            if done_rx
                .recv_timeout(std::time::Duration::from_millis(150))
                .is_ok()
                && let Some(handle) = self.join_handle.take()
            {
                let _ = handle.join();
            } else {
                self.join_handle.take();
            }
        } else if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}
