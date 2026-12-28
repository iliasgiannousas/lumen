use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use similar::{ChangeTag, DiffOp, TextDiff};

pub const MAX_GIT_DIFF_BYTES: usize = 1024 * 1024;
pub const MAX_GIT_DIFF_LINES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineDiffKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiffMarkers {
    pub lines: HashMap<usize, LineDiffKind>,
    pub deleted_after: HashSet<usize>,
    pub added_count: usize,
    pub modified_count: usize,
    pub deleted_count: usize,
}

impl DiffMarkers {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.deleted_after.is_empty()
    }

    pub fn hunk_start_lines(&self) -> Vec<usize> {
        let mut all: Vec<usize> = self
            .lines
            .keys()
            .copied()
            .chain(self.deleted_after.iter().copied())
            .collect();
        all.sort_unstable();
        all.dedup();

        let mut starts = Vec::new();
        let mut prev: Option<usize> = None;
        for line in all {
            if prev.is_none_or(|p| p + 1 != line) {
                starts.push(line);
            }
            prev = Some(line);
        }
        starts
    }

    pub fn next_hunk_line(&self, from_line: usize) -> Option<usize> {
        let starts = self.hunk_start_lines();
        if starts.is_empty() {
            return None;
        }
        starts
            .iter()
            .copied()
            .find(|&h| h > from_line)
            .or_else(|| starts.first().copied())
    }

    pub fn prev_hunk_line(&self, from_line: usize) -> Option<usize> {
        let starts = self.hunk_start_lines();
        if starts.is_empty() {
            return None;
        }
        starts
            .iter()
            .copied()
            .rfind(|&h| h < from_line)
            .or_else(|| starts.last().copied())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffHunkLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunkLine {
    pub kind: DiffHunkLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
    pub has_newline: bool,
    pub(crate) old_has_cr: bool,
    pub(crate) new_has_cr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub header: String,
    pub lines: Vec<DiffHunkLine>,
}

impl DiffHunk {
    pub fn added_count(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.kind == DiffHunkLineKind::Added)
            .count()
    }

    pub fn removed_count(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.kind == DiffHunkLineKind::Removed)
            .count()
    }

    /// Returns the 0-based line in the new text where this hunk begins (or the
    /// line immediately preceding a pure deletion at the end of a block).
    pub fn anchor_line_0based(&self) -> usize {
        if let Some(first_changed) = self
            .lines
            .iter()
            .find(|l| l.kind != DiffHunkLineKind::Context)
        {
            if let Some(new_l) = first_changed.new_line {
                return new_l.saturating_sub(1);
            }
            // Pure deletion: find nearest context line's new_line or use new_start.
            if let Some(prev_ctx) = self
                .lines
                .iter()
                .take_while(|l| l.kind == DiffHunkLineKind::Context)
                .last()
                && let Some(new_l) = prev_ctx.new_line
            {
                return new_l.saturating_sub(1);
            }
        }
        self.new_start.saturating_sub(1)
    }

    pub fn contains_new_line(&self, line_0based: usize) -> bool {
        let line_1based = line_0based + 1;
        let has_changed_at_line = self
            .lines
            .iter()
            .any(|l| l.kind != DiffHunkLineKind::Context && l.new_line == Some(line_1based));
        if has_changed_at_line {
            return true;
        }
        // For pure deletions (where removed lines have new_line == None), match
        // the anchor line in the new buffer.
        let has_pure_deletion = self
            .lines
            .iter()
            .any(|l| l.kind == DiffHunkLineKind::Removed)
            && !self.lines.iter().any(|l| l.kind == DiffHunkLineKind::Added);
        has_pure_deletion && self.anchor_line_0based() == line_0based
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideBySideCellKind {
    Context,
    Added,
    Removed,
    Modified,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideBySideRow {
    pub left_line: Option<usize>,
    pub left_text: Option<String>,
    pub left_kind: SideBySideCellKind,
    pub right_line: Option<usize>,
    pub right_text: Option<String>,
    pub right_kind: SideBySideCellKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHeadStatus {
    Tracked,
    Untracked,
    NotGitRepo,
    Ignored,
    Binary,
    TooLarge,
    GitUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHeadResult {
    pub status: GitHeadStatus,
    pub head_text: Option<String>,
    pub repo_root: Option<PathBuf>,
    pub relative_path: Option<String>,
}

fn normalize_line_endings_cow(s: &str) -> Cow<'_, str> {
    if !s.contains('\r') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

fn count_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            count += 1;
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
        } else if bytes[i] == b'\n' {
            count += 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    let last = bytes[bytes.len() - 1];
    if last != b'\n' && last != b'\r' {
        count += 1;
    }
    count
}

pub fn exceeds_diff_caps(text: &str) -> bool {
    text.len() > MAX_GIT_DIFF_BYTES
        || text.as_bytes().contains(&0)
        || count_lines(text.as_bytes()) > MAX_GIT_DIFF_LINES
}

pub fn compute_line_diff(head_text: &str, working_text: &str) -> DiffMarkers {
    let head_norm = normalize_line_endings_cow(head_text);
    let work_norm = normalize_line_endings_cow(working_text);

    let diff = TextDiff::from_lines(head_norm.as_ref(), work_norm.as_ref());
    let raw_ops = diff.ops();
    let mut ops: Vec<DiffOp> = Vec::with_capacity(raw_ops.len());
    for &op in raw_ops {
        match (ops.last_mut(), op) {
            (
                Some(DiffOp::Delete {
                    old_index: d_old,
                    old_len: d_old_len,
                    new_index: d_new,
                }),
                DiffOp::Insert {
                    new_index: i_new,
                    new_len: i_new_len,
                    ..
                },
            ) if *d_new == i_new => {
                let merged = DiffOp::Replace {
                    old_index: *d_old,
                    old_len: *d_old_len,
                    new_index: *d_new,
                    new_len: i_new_len,
                };
                *ops.last_mut().unwrap() = merged;
            }
            _ => ops.push(op),
        }
    }

    let mut markers = DiffMarkers::default();

    for op in ops {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for line in new_index..new_index + new_len {
                    markers.lines.insert(line, LineDiffKind::Added);
                }
                markers.added_count += new_len;
            }
            DiffOp::Delete {
                old_len, new_index, ..
            } => {
                markers.deleted_count += old_len;
                if new_index > 0 {
                    markers.deleted_after.insert(new_index - 1);
                } else {
                    markers.lines.entry(0).or_insert(LineDiffKind::Deleted);
                }
            }
            DiffOp::Replace {
                old_len,
                new_index,
                new_len,
                ..
            } => {
                let paired = old_len.min(new_len);
                for i in 0..paired {
                    markers.lines.insert(new_index + i, LineDiffKind::Modified);
                }
                markers.modified_count += paired;

                if new_len > old_len {
                    for i in paired..new_len {
                        markers.lines.insert(new_index + i, LineDiffKind::Added);
                    }
                    markers.added_count += new_len - old_len;
                } else if old_len > new_len {
                    markers.deleted_count += old_len - new_len;
                    if paired > 0 {
                        markers.deleted_after.insert(new_index + paired - 1);
                    } else if new_index > 0 {
                        markers.deleted_after.insert(new_index - 1);
                    } else {
                        markers.lines.entry(0).or_insert(LineDiffKind::Deleted);
                    }
                }
            }
        }
    }

    markers
}

pub fn compute_line_diff_guarded(
    head_text: Option<&str>,
    working_text: &str,
    is_untracked: bool,
) -> DiffMarkers {
    if exceeds_diff_caps(working_text) {
        return DiffMarkers::default();
    }
    if is_untracked {
        return compute_line_diff("", working_text);
    }
    match head_text {
        Some(head) => {
            if exceeds_diff_caps(head) {
                DiffMarkers::default()
            } else {
                compute_line_diff(head, working_text)
            }
        }
        None => DiffMarkers::default(),
    }
}

fn strip_line_newline(s: &str) -> (&str, bool) {
    if let Some(stripped) = s.strip_suffix('\n') {
        (stripped, true)
    } else {
        (s, false)
    }
}

fn collect_line_has_cr(s: &str) -> Vec<bool> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut line_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                out.push(true);
                i += 2;
            } else {
                out.push(false);
                i += 1;
            }
            line_start = i;
        } else if bytes[i] == b'\n' {
            out.push(false);
            i += 1;
            line_start = i;
        } else {
            i += 1;
        }
    }
    if line_start < bytes.len() {
        out.push(false);
    }
    out
}

pub fn compute_hunks(old_text: &str, new_text: &str, context_lines: usize) -> Vec<DiffHunk> {
    let old_norm = normalize_line_endings_cow(old_text);
    let new_norm = normalize_line_endings_cow(new_text);
    let old_cr = collect_line_has_cr(old_text);
    let new_cr = collect_line_has_cr(new_text);

    let diff = TextDiff::from_lines(old_norm.as_ref(), new_norm.as_ref());
    let groups = diff.grouped_ops(context_lines);
    let mut hunks = Vec::with_capacity(groups.len());

    for group in groups {
        let Some(first) = group.first() else {
            continue;
        };
        let Some(last) = group.last() else {
            continue;
        };

        let old_min = first.old_range().start;
        let old_max = last.old_range().end;
        let new_min = first.new_range().start;
        let new_max = last.new_range().end;

        let old_count = old_max.saturating_sub(old_min);
        let new_count = new_max.saturating_sub(new_min);
        let old_start = if old_count == 0 { old_min } else { old_min + 1 };
        let new_start = if new_count == 0 { new_min } else { new_min + 1 };
        let header = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@");

        let mut lines = Vec::new();
        for op in &group {
            for change in diff.iter_changes(op) {
                let kind = match change.tag() {
                    ChangeTag::Equal => DiffHunkLineKind::Context,
                    ChangeTag::Delete => DiffHunkLineKind::Removed,
                    ChangeTag::Insert => DiffHunkLineKind::Added,
                };
                let (text, has_newline) = strip_line_newline(change.value());
                let old_has_cr = change
                    .old_index()
                    .and_then(|idx| old_cr.get(idx).copied())
                    .unwrap_or(false);
                let new_has_cr = change
                    .new_index()
                    .and_then(|idx| new_cr.get(idx).copied())
                    .unwrap_or(false);
                lines.push(DiffHunkLine {
                    kind,
                    old_line: change.old_index().map(|i| i + 1),
                    new_line: change.new_index().map(|i| i + 1),
                    text: text.to_string(),
                    has_newline: has_newline && !change.missing_newline(),
                    old_has_cr,
                    new_has_cr,
                });
            }
        }

        hunks.push(DiffHunk {
            old_start,
            old_count,
            new_start,
            new_count,
            header,
            lines,
        });
    }

    hunks
}

pub fn build_hunk_patch(rel_path: &str, hunk: &DiffHunk) -> String {
    build_hunk_patch_inner(rel_path, hunk, false, false)
}

pub fn build_hunk_patch_with_eol(
    rel_path: &str,
    hunk: &DiffHunk,
    prefer_new_context_eol: bool,
) -> String {
    build_hunk_patch_inner(rel_path, hunk, true, prefer_new_context_eol)
}

pub fn hunk_has_mixed_context_cr(hunk: &DiffHunk) -> bool {
    hunk.lines
        .iter()
        .any(|l| l.kind == DiffHunkLineKind::Context && l.old_has_cr != l.new_has_cr)
}

fn build_hunk_patch_inner(
    rel_path: &str,
    hunk: &DiffHunk,
    preserve_cr: bool,
    prefer_new_context_eol: bool,
) -> String {
    let clean_path = rel_path.trim_start_matches("./");
    let mut patch = String::new();
    patch.push_str(&format!("diff --git a/{clean_path} b/{clean_path}\n"));
    patch.push_str(&format!("--- a/{clean_path}\n"));
    patch.push_str(&format!("+++ b/{clean_path}\n"));
    patch.push_str(&hunk.header);
    patch.push('\n');

    for line in &hunk.lines {
        let prefix = match line.kind {
            DiffHunkLineKind::Context => ' ',
            DiffHunkLineKind::Added => '+',
            DiffHunkLineKind::Removed => '-',
        };
        patch.push(prefix);
        patch.push_str(&line.text);
        if preserve_cr && line.has_newline {
            let has_cr = match line.kind {
                DiffHunkLineKind::Context => {
                    if prefer_new_context_eol {
                        line.new_has_cr
                    } else {
                        line.old_has_cr
                    }
                }
                DiffHunkLineKind::Removed => line.old_has_cr,
                DiffHunkLineKind::Added => line.new_has_cr,
            };
            if has_cr {
                patch.push('\r');
            }
        }
        patch.push('\n');
        if !line.has_newline {
            patch.push_str("\\ No newline at end of file\n");
        }
    }

    patch
}

pub fn compute_side_by_side_diff(old_text: &str, new_text: &str) -> Vec<SideBySideRow> {
    let old_norm = normalize_line_endings_cow(old_text);
    let new_norm = normalize_line_endings_cow(new_text);

    let diff = TextDiff::from_lines(old_norm.as_ref(), new_norm.as_ref());

    let raw_ops = diff.ops();
    let mut ops: Vec<DiffOp> = Vec::with_capacity(raw_ops.len());
    for &op in raw_ops {
        match (ops.last_mut(), op) {
            (
                Some(DiffOp::Delete {
                    old_index: d_old,
                    old_len: d_old_len,
                    new_index: d_new,
                }),
                DiffOp::Insert {
                    new_index: i_new,
                    new_len: i_new_len,
                    ..
                },
            ) if *d_new == i_new => {
                *ops.last_mut().unwrap() = DiffOp::Replace {
                    old_index: *d_old,
                    old_len: *d_old_len,
                    new_index: *d_new,
                    new_len: i_new_len,
                };
            }
            _ => ops.push(op),
        }
    }

    let old_line_at = |idx: usize| -> String {
        diff.old_slice(idx)
            .map_or_else(String::new, |s| strip_line_newline(s).0.to_string())
    };
    let new_line_at = |idx: usize| -> String {
        diff.new_slice(idx)
            .map_or_else(String::new, |s| strip_line_newline(s).0.to_string())
    };

    let mut rows = Vec::new();
    for op in ops {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for i in 0..len {
                    let left_text = old_line_at(old_index + i);
                    let right_text = new_line_at(new_index + i);
                    rows.push(SideBySideRow {
                        left_line: Some(old_index + i + 1),
                        left_text: Some(left_text),
                        left_kind: SideBySideCellKind::Context,
                        right_line: Some(new_index + i + 1),
                        right_text: Some(right_text),
                        right_kind: SideBySideCellKind::Context,
                    });
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                for i in 0..old_len {
                    let left_text = old_line_at(old_index + i);
                    rows.push(SideBySideRow {
                        left_line: Some(old_index + i + 1),
                        left_text: Some(left_text),
                        left_kind: SideBySideCellKind::Removed,
                        right_line: None,
                        right_text: None,
                        right_kind: SideBySideCellKind::Empty,
                    });
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for i in 0..new_len {
                    let right_text = new_line_at(new_index + i);
                    rows.push(SideBySideRow {
                        left_line: None,
                        left_text: None,
                        left_kind: SideBySideCellKind::Empty,
                        right_line: Some(new_index + i + 1),
                        right_text: Some(right_text),
                        right_kind: SideBySideCellKind::Added,
                    });
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let total = old_len.max(new_len);
                let paired = old_len.min(new_len);
                for i in 0..total {
                    if i < paired {
                        let left_text = old_line_at(old_index + i);
                        let right_text = new_line_at(new_index + i);
                        rows.push(SideBySideRow {
                            left_line: Some(old_index + i + 1),
                            left_text: Some(left_text),
                            left_kind: SideBySideCellKind::Modified,
                            right_line: Some(new_index + i + 1),
                            right_text: Some(right_text),
                            right_kind: SideBySideCellKind::Modified,
                        });
                    } else if i < old_len {
                        let left_text = old_line_at(old_index + i);
                        rows.push(SideBySideRow {
                            left_line: Some(old_index + i + 1),
                            left_text: Some(left_text),
                            left_kind: SideBySideCellKind::Removed,
                            right_line: None,
                            right_text: None,
                            right_kind: SideBySideCellKind::Empty,
                        });
                    } else {
                        let right_text = new_line_at(new_index + i);
                        rows.push(SideBySideRow {
                            left_line: None,
                            left_text: None,
                            left_kind: SideBySideCellKind::Empty,
                            right_line: Some(new_index + i + 1),
                            right_text: Some(right_text),
                            right_kind: SideBySideCellKind::Added,
                        });
                    }
                }
            }
        }
    }

    rows
}

pub fn to_git_relative_path(repo_root: &Path, file_path: &Path) -> Option<String> {
    let root_norm = strip_windows_verbatim_prefix(&canonicalize_best_effort(repo_root));
    let file_norm = strip_windows_verbatim_prefix(&canonicalize_best_effort(file_path));

    let rel = file_norm.strip_prefix(&root_norm).ok()?;
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if !s.is_empty() {
                    parts.push(s.into_owned());
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

pub fn fetch_git_head_content(file_path: &Path) -> GitHeadResult {
    let empty_res = |status: GitHeadStatus| GitHeadResult {
        status,
        head_text: None,
        repo_root: None,
        relative_path: None,
    };

    if file_path.as_os_str().is_empty() {
        return empty_res(GitHeadStatus::NotGitRepo);
    }

    let Some(abs_path) = absolutize_lexical(file_path) else {
        return empty_res(GitHeadStatus::NotGitRepo);
    };

    let Some(parent_dir) = abs_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return empty_res(GitHeadStatus::NotGitRepo);
    };

    if let Ok(meta) = fs::metadata(&abs_path)
        && meta.is_file()
        && meta.len() > MAX_GIT_DIFF_BYTES as u64
    {
        return empty_res(GitHeadStatus::TooLarge);
    }

    if !parent_dir.is_dir() {
        return empty_res(GitHeadStatus::NotGitRepo);
    }

    let rev_parse_out = match git_command()
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(parent_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return empty_res(GitHeadStatus::GitUnavailable);
        }
        Err(_) => return empty_res(GitHeadStatus::NotGitRepo),
    };

    if !rev_parse_out.status.success() {
        return empty_res(GitHeadStatus::NotGitRepo);
    }

    let top_raw = String::from_utf8_lossy(&rev_parse_out.stdout);
    let top_trimmed = top_raw.trim_end_matches(['\r', '\n']);
    if top_trimmed.is_empty() {
        return empty_res(GitHeadStatus::NotGitRepo);
    }
    let repo_root = PathBuf::from(top_trimmed);

    let Some(rel_path) = to_git_relative_path(&repo_root, &abs_path) else {
        return GitHeadResult {
            status: GitHeadStatus::NotGitRepo,
            head_text: None,
            repo_root: Some(repo_root),
            relative_path: None,
        };
    };

    let spec = format!("HEAD:{rel_path}");
    let mut child = match git_command()
        .arg("-C")
        .arg(&repo_root)
        .arg("show")
        .arg(&spec)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return empty_res(GitHeadStatus::GitUnavailable);
        }
        Err(_) => {
            return GitHeadResult {
                status: GitHeadStatus::NotGitRepo,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
    };

    let mut head_bytes = Vec::new();
    let read_result = if let Some(stdout) = child.stdout.take() {
        stdout
            .take((MAX_GIT_DIFF_BYTES + 1) as u64)
            .read_to_end(&mut head_bytes)
    } else {
        Ok(0)
    };

    if head_bytes.len() > MAX_GIT_DIFF_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return GitHeadResult {
            status: GitHeadStatus::TooLarge,
            head_text: None,
            repo_root: Some(repo_root),
            relative_path: Some(rel_path),
        };
    }

    let show_status = match child.wait() {
        Ok(s) => s,
        Err(_) => {
            return GitHeadResult {
                status: GitHeadStatus::NotGitRepo,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
    };

    if read_result.is_ok() && show_status.success() {
        if head_bytes.contains(&0) {
            return GitHeadResult {
                status: GitHeadStatus::Binary,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
        return match String::from_utf8(head_bytes) {
            Ok(text) => GitHeadResult {
                status: GitHeadStatus::Tracked,
                head_text: Some(text),
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            },
            Err(_) => GitHeadResult {
                status: GitHeadStatus::Binary,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            },
        };
    }

    // Absent in HEAD: check if ignored first.
    if let Ok(ignore_status) = git_command()
        .arg("-C")
        .arg(&repo_root)
        .args(["check-ignore", "-q", "--", &rel_path])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        && ignore_status.success()
    {
        return GitHeadResult {
            status: GitHeadStatus::Ignored,
            head_text: None,
            repo_root: Some(repo_root),
            relative_path: Some(rel_path),
        };
    }

    if abs_path.is_file() {
        let Ok(file) = File::open(&abs_path) else {
            return GitHeadResult {
                status: GitHeadStatus::NotGitRepo,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        };
        let mut work_bytes = Vec::new();
        if file
            .take((MAX_GIT_DIFF_BYTES + 1) as u64)
            .read_to_end(&mut work_bytes)
            .is_err()
        {
            return GitHeadResult {
                status: GitHeadStatus::NotGitRepo,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
        if work_bytes.len() > MAX_GIT_DIFF_BYTES {
            return GitHeadResult {
                status: GitHeadStatus::TooLarge,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
        if work_bytes.contains(&0) || std::str::from_utf8(&work_bytes).is_err() {
            return GitHeadResult {
                status: GitHeadStatus::Binary,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
        if count_lines(&work_bytes) > MAX_GIT_DIFF_LINES {
            return GitHeadResult {
                status: GitHeadStatus::TooLarge,
                head_text: None,
                repo_root: Some(repo_root),
                relative_path: Some(rel_path),
            };
        }
        return GitHeadResult {
            status: GitHeadStatus::Untracked,
            head_text: None,
            repo_root: Some(repo_root),
            relative_path: Some(rel_path),
        };
    }

    GitHeadResult {
        status: GitHeadStatus::NotGitRepo,
        head_text: None,
        repo_root: Some(repo_root),
        relative_path: Some(rel_path),
    }
}

fn git_command() -> Command {
    let mut cmd = Command::new("git");
    cmd.stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn absolutize_lexical(path: &Path) -> Option<PathBuf> {
    let joined = if path.is_relative() {
        std::env::current_dir().ok()?.join(path)
    } else {
        path.to_path_buf()
    };
    Some(clean_lexical(&joined))
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }

    let cleaned = clean_lexical(path);
    let mut tail: Vec<&OsStr> = Vec::new();
    let mut cur = cleaned.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name);
        }
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            let mut out = canon_parent;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return out;
        }
        cur = parent;
    }
    cleaned
}

fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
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
    fn pure_additions_and_deletions_including_bof_and_eof() {
        let add = compute_line_diff("a\nc\n", "a\nb\nc\nd\n");
        assert_eq!(add.added_count, 2);
        assert_eq!(add.modified_count, 0);
        assert_eq!(add.deleted_count, 0);
        assert_eq!(add.lines.get(&1), Some(&LineDiffKind::Added));
        assert_eq!(add.lines.get(&3), Some(&LineDiffKind::Added));
        assert!(add.deleted_after.is_empty());

        let del_mid = compute_line_diff("a\nb\nc\nd\n", "a\nd\n");
        assert_eq!(del_mid.deleted_count, 2);
        assert_eq!(del_mid.added_count, 0);
        assert_eq!(del_mid.modified_count, 0);
        assert!(del_mid.deleted_after.contains(&0));
        assert!(del_mid.lines.is_empty());

        let del_bof = compute_line_diff("first\nsecond\nthird\n", "second\nthird\n");
        assert_eq!(del_bof.deleted_count, 1);
        assert_eq!(del_bof.lines.get(&0), Some(&LineDiffKind::Deleted));
        assert!(del_bof.deleted_after.is_empty());
    }

    #[test]
    fn paired_replace_with_surplus_added_or_deleted() {
        let more_new = compute_line_diff("a\nb\nc\n", "a\nB1\nB2\nB3\nc\n");
        assert_eq!(more_new.modified_count, 1);
        assert_eq!(more_new.added_count, 2);
        assert_eq!(more_new.deleted_count, 0);
        assert_eq!(more_new.lines.get(&1), Some(&LineDiffKind::Modified));
        assert_eq!(more_new.lines.get(&2), Some(&LineDiffKind::Added));
        assert_eq!(more_new.lines.get(&3), Some(&LineDiffKind::Added));

        let more_old = compute_line_diff("a\nb1\nb2\nb3\nc\n", "a\nB\nc\n");
        assert_eq!(more_old.modified_count, 1);
        assert_eq!(more_old.added_count, 0);
        assert_eq!(more_old.deleted_count, 2);
        assert_eq!(more_old.lines.get(&1), Some(&LineDiffKind::Modified));
        assert!(more_old.deleted_after.contains(&1));
    }

    #[test]
    fn crlf_and_cr_normalization_parity() {
        let crlf_same = compute_line_diff("one\ntwo\nthree\n", "one\r\ntwo\r\nthree\r\n");
        assert!(crlf_same.is_empty());

        let cr_same = compute_line_diff("one\r\ntwo\r\n", "one\rtwo\r");
        assert!(cr_same.is_empty());

        let crlf_edit = compute_line_diff("one\r\ntwo\r\nthree\r\n", "one\ntwo_mod\nthree\nfour\n");
        assert_eq!(crlf_edit.modified_count, 1);
        assert_eq!(crlf_edit.added_count, 1);
        assert_eq!(crlf_edit.lines.get(&1), Some(&LineDiffKind::Modified));
        assert_eq!(crlf_edit.lines.get(&3), Some(&LineDiffKind::Added));
    }

    #[test]
    fn hunk_navigation_starts_and_wrapping() {
        let empty = DiffMarkers::default();
        assert!(empty.is_empty());
        assert!(empty.hunk_start_lines().is_empty());
        assert_eq!(empty.next_hunk_line(0), None);
        assert_eq!(empty.prev_hunk_line(0), None);

        let markers = compute_line_diff(
            "0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n",
            "0\n1_m\n2_m\n3\n4\n6\n7\n8\n8_a\n9\n",
        );
        // Modified at 1,2 -> hunk 1; deleted 5 after line 4 -> hunk 4; added 8_a at 8 -> hunk 8
        let starts = markers.hunk_start_lines();
        assert_eq!(starts, vec![1, 4, 8]);
        assert_eq!(markers.next_hunk_line(0), Some(1));
        assert_eq!(markers.next_hunk_line(1), Some(4));
        assert_eq!(markers.next_hunk_line(4), Some(8));
        assert_eq!(markers.next_hunk_line(8), Some(1));
        assert_eq!(markers.prev_hunk_line(8), Some(4));
        assert_eq!(markers.prev_hunk_line(4), Some(1));
        assert_eq!(markers.prev_hunk_line(1), Some(8));
        assert_eq!(markers.prev_hunk_line(0), Some(8));
    }

    #[test]
    fn caps_and_guarded_diff() {
        let exact_lines = "x\n".repeat(MAX_GIT_DIFF_LINES);
        assert!(!exceeds_diff_caps(&exact_lines));
        let over_lines = "x\n".repeat(MAX_GIT_DIFF_LINES + 1);
        assert!(exceeds_diff_caps(&over_lines));
        assert!(compute_line_diff_guarded(Some(&exact_lines), &over_lines, false).is_empty());

        let over_bytes = "a".repeat(MAX_GIT_DIFF_BYTES + 1);
        assert!(exceeds_diff_caps(&over_bytes));
        assert!(compute_line_diff_guarded(Some("a"), &over_bytes, false).is_empty());

        assert!(exceeds_diff_caps("abc\0def"));
        assert!(compute_line_diff_guarded(Some("abc"), "abc\0def", false).is_empty());

        let untracked = compute_line_diff_guarded(None, "l0\nl1\n", true);
        assert_eq!(untracked.added_count, 2);
        assert_eq!(untracked.lines.get(&0), Some(&LineDiffKind::Added));
        assert_eq!(untracked.lines.get(&1), Some(&LineDiffKind::Added));
    }

    #[test]
    fn relative_path_normalization_and_prefix_stripping() {
        assert_eq!(
            to_git_relative_path(Path::new("/repo/root"), Path::new("/repo/root/src/lib.rs")),
            Some("src/lib.rs".to_string())
        );
        assert_eq!(
            to_git_relative_path(Path::new("/repo/root"), Path::new("/repo/root")),
            None
        );
        assert_eq!(
            to_git_relative_path(Path::new("/repo/root"), Path::new("/other/file.rs")),
            None
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\repo\a.rs")),
            PathBuf::from(r"C:\repo\a.rs")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\a.rs")),
            PathBuf::from(r"\\server\share\a.rs")
        );
    }

    #[test]
    fn fetch_git_head_content_non_git_and_repo_states() {
        let base = std::env::temp_dir().join(format!("lumen_git_diff_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let non_git = base.join("non_git");
        fs::create_dir_all(&non_git).unwrap();
        let non_git_file = non_git.join("plain.txt");
        fs::write(&non_git_file, "hello\n").unwrap();

        let non_git_res = fetch_git_head_content(&non_git_file);
        assert!(matches!(
            non_git_res.status,
            GitHeadStatus::NotGitRepo | GitHeadStatus::GitUnavailable
        ));
        assert!(non_git_res.head_text.is_none());

        let git_ok = Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|s| s.status.success());
        if git_ok {
            let repo = base.join("repo");
            fs::create_dir_all(repo.join("src")).unwrap();
            assert!(
                Command::new("git")
                    .arg("init")
                    .current_dir(&repo)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            assert!(
                Command::new("git")
                    .args(["config", "user.email", "test@example.com"])
                    .current_dir(&repo)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            assert!(
                Command::new("git")
                    .args(["config", "user.name", "Test User"])
                    .current_dir(&repo)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );

            fs::write(repo.join(".gitignore"), "*.ignored\n").unwrap();
            let tracked = repo.join("src/main.rs");
            fs::write(&tracked, "fn main() {}\n").unwrap();
            let bin_file = repo.join("bin.dat");
            fs::write(&bin_file, b"abc\0def").unwrap();
            assert!(
                Command::new("git")
                    .args(["add", ".gitignore", "src/main.rs", "bin.dat"])
                    .current_dir(&repo)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            assert!(
                Command::new("git")
                    .args(["commit", "-m", "init"])
                    .current_dir(&repo)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );

            fs::write(&tracked, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
            let tracked_res = fetch_git_head_content(&tracked);
            assert_eq!(tracked_res.status, GitHeadStatus::Tracked);
            assert_eq!(tracked_res.head_text.as_deref(), Some("fn main() {}\n"));
            assert_eq!(tracked_res.relative_path.as_deref(), Some("src/main.rs"));

            let bin_res = fetch_git_head_content(&bin_file);
            assert_eq!(bin_res.status, GitHeadStatus::Binary);

            let untracked = repo.join("src/new.rs");
            fs::write(&untracked, "pub fn x() {}\n").unwrap();
            let untracked_res = fetch_git_head_content(&untracked);
            assert_eq!(untracked_res.status, GitHeadStatus::Untracked);
            assert_eq!(untracked_res.head_text, None);
            assert_eq!(untracked_res.relative_path.as_deref(), Some("src/new.rs"));

            let ignored = repo.join("temp.ignored");
            fs::write(&ignored, "secret\n").unwrap();
            let ignored_res = fetch_git_head_content(&ignored);
            assert_eq!(ignored_res.status, GitHeadStatus::Ignored);

            let huge = repo.join("huge.txt");
            fs::write(&huge, vec![b'a'; MAX_GIT_DIFF_BYTES + 1]).unwrap();
            let huge_res = fetch_git_head_content(&huge);
            assert_eq!(huge_res.status, GitHeadStatus::TooLarge);
        }

        let _ = fs::remove_dir_all(&base);
    }
}
