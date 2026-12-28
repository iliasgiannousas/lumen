use std::io;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::WalkBuilder;
use similar::{ChangeTag, TextDiff};

use crate::encoding::{FileEncoding, decode_bytes, encode_raw_str};
use crate::search::expand_regex_replacement;
use crate::write_bytes_atomic;

pub const DEFAULT_MAX_TOTAL_MATCHES: usize = 500;
pub const DEFAULT_MAX_PER_FILE: usize = 20;
pub const MAX_PREVIEW_CHARS: usize = 160;

const PROGRESS_BATCH_FILES: usize = 16;
const PROGRESS_BATCH_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub max_total_matches: usize,
    pub max_per_file: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            query: String::new(),
            case_sensitive: false,
            use_regex: false,
            max_total_matches: DEFAULT_MAX_TOTAL_MATCHES,
            max_per_file: DEFAULT_MAX_PER_FILE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// 0-based line index.
    pub line: usize,
    /// 0-based Unicode scalar (`char`) start column on `line`.
    pub col_start: usize,
    /// 0-based Unicode scalar (`char`) end column on `line`.
    pub col_end: usize,
    /// Single-line trimmed UTF-8 preview (<= 160 chars, char-boundary safe).
    pub byte_line_preview: String,
    /// UTF-8 byte range inside `byte_line_preview` for the matched substring.
    pub preview_match_range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSearchGroup {
    pub path: PathBuf,
    pub relative_path: String,
    pub matches: Vec<SearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchReport {
    pub groups: Vec<FileSearchGroup>,
    pub total_matches: usize,
    pub files_matched: usize,
    pub truncated: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectSearchOptions {
    pub base: SearchOptions,
    pub whole_word: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceDiffLineKind {
    Context,
    Delete,
    Insert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectReplacePreviewLine {
    pub kind: ReplaceDiffLineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectReplaceFilePlan {
    pub path: PathBuf,
    pub relative_path: String,
    pub match_count: usize,
    pub encoding: FileEncoding,
    pub original_text: String,
    pub replaced_text: String,
    pub preview_lines: Vec<ProjectReplacePreviewLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectReplacePlan {
    pub files: Vec<ProjectReplaceFilePlan>,
    pub total_replacements: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectReplaceApplyResult {
    pub files_modified: usize,
    pub replacements_applied: usize,
    pub modified_paths: Vec<PathBuf>,
}

pub fn run_project_search<F>(
    root: &Path,
    options: &SearchOptions,
    cancel_check: F,
) -> Result<SearchReport, String>
where
    F: FnMut() -> bool,
{
    run_project_search_with_progress(root, options, cancel_check, |_, _| {})
}

/// Runs project-wide search and streams newly matched `FileSearchGroup` batches
/// via `on_batch(batch, done)`.
///
/// Intermediate batches are emitted with `done = false` whenever at least 16 files
/// accumulate or 50ms elapses since the previous flush. When the walk finishes
/// without cancellation, a final `on_batch(remaining, true)` completion call is
/// emitted.
pub fn run_project_search_with_progress<F, P>(
    root: &Path,
    options: &SearchOptions,
    cancel_check: F,
    on_batch: P,
) -> Result<SearchReport, String>
where
    F: FnMut() -> bool,
    P: FnMut(&[FileSearchGroup], bool),
{
    run_project_search_impl(root, options, false, cancel_check, on_batch)
}

pub fn run_project_search_with_progress_ex<F, P>(
    root: &Path,
    options: &ProjectSearchOptions,
    cancel_check: F,
    on_batch: P,
) -> Result<SearchReport, String>
where
    F: FnMut() -> bool,
    P: FnMut(&[FileSearchGroup], bool),
{
    run_project_search_impl(
        root,
        &options.base,
        options.whole_word,
        cancel_check,
        on_batch,
    )
}

fn run_project_search_impl<F, P>(
    root: &Path,
    options: &SearchOptions,
    whole_word: bool,
    mut cancel_check: F,
    mut on_batch: P,
) -> Result<SearchReport, String>
where
    F: FnMut() -> bool,
    P: FnMut(&[FileSearchGroup], bool),
{
    if options.query.is_empty() || options.max_total_matches == 0 || options.max_per_file == 0 {
        return Ok(SearchReport::default());
    }

    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!options.case_sensitive)
        .fixed_strings(!options.use_regex)
        .word(whole_word)
        .multi_line(false)
        .build(&options.query)
        .map_err(|err| err.to_string())?;

    if !root.exists() {
        return Ok(SearchReport::default());
    }

    if cancel_check() {
        return Ok(SearchReport {
            cancelled: true,
            ..SearchReport::default()
        });
    }

    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .line_number(true)
        .build();

    let mut walker_builder = WalkBuilder::new(root);
    walker_builder
        .require_git(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .hidden(false)
        .threads(1)
        .filter_entry(|entry| {
            if entry.depth() > 0 && entry.file_type().is_some_and(|ft| ft.is_dir()) {
                let name = entry.file_name();
                if name == ".git" || name == "target" || name == "node_modules" {
                    return false;
                }
            }
            true
        });

    let mut report = SearchReport::default();
    let mut pending_batch: Vec<FileSearchGroup> = Vec::new();
    let mut last_flush = Instant::now();

    for result in walker_builder.build() {
        if cancel_check() {
            report.cancelled = true;
            break;
        }

        let Ok(entry) = result else {
            continue;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }

        let full_path = entry.into_path();
        let remaining_total = options
            .max_total_matches
            .saturating_sub(report.total_matches);
        if remaining_total == 0 {
            report.truncated = true;
            break;
        }

        let mut hits = Vec::new();
        let mut cancelled = false;
        let mut hit_total_cap = false;

        let search_res = {
            let mut sink = FileSink {
                matcher: &matcher,
                hits: &mut hits,
                remaining_total,
                max_per_file: options.max_per_file,
                cancel_check: &mut cancel_check,
                cancelled: &mut cancelled,
                hit_total_cap: &mut hit_total_cap,
            };
            searcher.search_path(&matcher, &full_path, &mut sink)
        };

        if cancelled {
            report.cancelled = true;
            break;
        }

        if search_res.is_err() {
            // Skip unreadable files without aborting the workspace search.
            continue;
        }

        if !hits.is_empty() {
            let rel = full_path.strip_prefix(root).unwrap_or(&full_path);
            let relative_path = normalize_relative_path(rel, &full_path);
            let group = FileSearchGroup {
                path: full_path,
                relative_path,
                matches: hits,
            };
            report.total_matches += group.matches.len();
            report.files_matched += 1;
            report.groups.push(group.clone());
            pending_batch.push(group);
        }

        if hit_total_cap || report.total_matches >= options.max_total_matches {
            report.truncated = true;
            break;
        }

        if pending_batch.len() >= PROGRESS_BATCH_FILES
            || (!pending_batch.is_empty() && last_flush.elapsed() >= PROGRESS_BATCH_INTERVAL)
        {
            on_batch(&pending_batch, false);
            pending_batch.clear();
            last_flush = Instant::now();
        }
    }

    if !report.cancelled {
        on_batch(&pending_batch, true);
    }

    Ok(report)
}

struct FileSink<'a, F> {
    matcher: &'a RegexMatcher,
    hits: &'a mut Vec<SearchHit>,
    remaining_total: usize,
    max_per_file: usize,
    cancel_check: &'a mut F,
    cancelled: &'a mut bool,
    hit_total_cap: &'a mut bool,
}

impl<F> Sink for FileSink<'_, F>
where
    F: FnMut() -> bool,
{
    type Error = io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        if (self.cancel_check)() {
            *self.cancelled = true;
            return Ok(false);
        }

        if self.hits.len() >= self.max_per_file {
            return Ok(false);
        }
        if self.remaining_total == 0 {
            *self.hit_total_cap = true;
            return Ok(false);
        }

        let line = mat.line_number().unwrap_or(1).saturating_sub(1) as usize;
        let raw_bytes = strip_line_terminator(mat.bytes());

        let mut raw_ranges: Vec<(usize, usize)> = Vec::new();
        let _ = self.matcher.find_iter(raw_bytes, |m| {
            raw_ranges.push((m.start(), m.end()));
            true
        });

        // Fallback if matcher only matched including trailing line terminator.
        if raw_ranges.is_empty() && raw_bytes.len() < mat.bytes().len() {
            let _ = self.matcher.find_iter(mat.bytes(), |m| {
                let s = m.start().min(raw_bytes.len());
                let e = m.end().min(raw_bytes.len()).max(s);
                raw_ranges.push((s, e));
                true
            });
        }

        if raw_ranges.is_empty() {
            return Ok(true);
        }

        let decoded = DecodedLine::from_bytes(raw_bytes);

        for (raw_start, raw_end) in raw_ranges {
            if self.hits.len() >= self.max_per_file {
                return Ok(false);
            }
            if self.remaining_total == 0 {
                *self.hit_total_cap = true;
                return Ok(false);
            }

            let ((col_start, lossy_start), (col_end, lossy_end)) =
                decoded.map_range(raw_start, raw_end);
            let (byte_line_preview, preview_match_range) =
                build_preview(decoded.as_str(), lossy_start, lossy_end);

            debug_assert!(byte_line_preview.is_char_boundary(preview_match_range.start));
            debug_assert!(byte_line_preview.is_char_boundary(preview_match_range.end));
            debug_assert!(preview_match_range.start <= preview_match_range.end);
            debug_assert!(preview_match_range.end <= byte_line_preview.len());
            debug_assert!(byte_line_preview.chars().count() <= MAX_PREVIEW_CHARS);

            self.hits.push(SearchHit {
                line,
                col_start,
                col_end,
                byte_line_preview,
                preview_match_range,
            });
            self.remaining_total -= 1;

            if self.remaining_total == 0 {
                *self.hit_total_cap = true;
                return Ok(false);
            }
            if self.hits.len() >= self.max_per_file {
                return Ok(false);
            }
        }

        Ok(true)
    }
}

fn strip_line_terminator(mut bytes: &[u8]) -> &[u8] {
    if bytes.ends_with(b"\n") {
        bytes = &bytes[..bytes.len() - 1];
    }
    if bytes.ends_with(b"\r") {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}

enum DecodedLine<'a> {
    Borrowed(&'a str),
    Lossy { raw: &'a [u8], text: String },
}

impl<'a> DecodedLine<'a> {
    fn from_bytes(raw: &'a [u8]) -> Self {
        match std::str::from_utf8(raw) {
            Ok(s) => Self::Borrowed(s),
            Err(_) => Self::Lossy {
                raw,
                text: String::from_utf8_lossy(raw).into_owned(),
            },
        }
    }

    fn as_str(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            Self::Lossy { text, .. } => text.as_str(),
        }
    }

    /// Maps a raw byte range `(raw_start, raw_end)` into
    /// `((col_start, utf8_byte_start), (col_end, utf8_byte_end))`.
    fn map_range(&self, raw_start: usize, raw_end: usize) -> ((usize, usize), (usize, usize)) {
        match self {
            Self::Borrowed(s) => {
                let b_start = floor_char_boundary(s, raw_start.min(s.len()));
                let b_end = ceil_char_boundary(s, raw_end.min(s.len())).max(b_start);
                let col_start = s[..b_start].chars().count();
                let col_end = col_start + s[b_start..b_end].chars().count();
                ((col_start, b_start), (col_end, b_end))
            }
            Self::Lossy { raw, text: _ } => {
                let clamped_start = raw_start.min(raw.len());
                let clamped_end = raw_end.min(raw.len()).max(clamped_start);
                let start_mapped = map_lossy_offset(raw, clamped_start, false);
                let end_mapped = map_lossy_offset(raw, clamped_end, true);
                let col_end = end_mapped.0.max(start_mapped.0);
                let byte_end = end_mapped.1.max(start_mapped.1);
                (start_mapped, (col_end, byte_end))
            }
        }
    }
}

fn map_lossy_offset(raw: &[u8], target: usize, round_up: bool) -> (usize, usize) {
    let mut raw_pos = 0usize;
    let mut lossy_byte_pos = 0usize;
    let mut char_pos = 0usize;

    for chunk in raw.utf8_chunks() {
        let valid = chunk.valid();
        let valid_len = valid.len();
        if target <= raw_pos + valid_len {
            let delta = target - raw_pos;
            let snapped = if round_up {
                ceil_char_boundary(valid, delta)
            } else {
                floor_char_boundary(valid, delta)
            };
            let chars_in = valid[..snapped].chars().count();
            return (char_pos + chars_in, lossy_byte_pos + snapped);
        }
        raw_pos += valid_len;
        lossy_byte_pos += valid_len;
        char_pos += valid.chars().count();

        let invalid = chunk.invalid();
        if !invalid.is_empty() {
            let inv_len = invalid.len();
            if target < raw_pos + inv_len {
                if round_up {
                    return (char_pos + 1, lossy_byte_pos + '\u{FFFD}'.len_utf8());
                } else {
                    return (char_pos, lossy_byte_pos);
                }
            }
            raw_pos += inv_len;
            lossy_byte_pos += '\u{FFFD}'.len_utf8();
            char_pos += 1;
        }
    }

    (char_pos, lossy_byte_pos)
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn build_preview(
    line: &str,
    match_start_byte: usize,
    match_end_byte: usize,
) -> (String, Range<usize>) {
    let trimmed = line.trim_start();
    let leading_ws_bytes = line.len() - trimmed.len();

    let m_start = floor_char_boundary(
        trimmed,
        match_start_byte
            .saturating_sub(leading_ws_bytes)
            .min(trimmed.len()),
    );
    let m_end = ceil_char_boundary(
        trimmed,
        match_end_byte
            .saturating_sub(leading_ws_bytes)
            .min(trimmed.len()),
    )
    .max(m_start);

    let total_chars = trimmed.chars().count();
    if total_chars <= MAX_PREVIEW_CHARS {
        return (trimmed.to_string(), m_start..m_end);
    }

    let match_char_start = trimmed[..m_start].chars().count();
    let match_char_len = trimmed[m_start..m_end].chars().count();
    let match_char_end = match_char_start + match_char_len;

    let (win_char_start, win_char_end) = if match_char_len >= MAX_PREVIEW_CHARS {
        let start = match_char_start;
        let has_prefix = start > 0;
        let reserve_prefix = if has_prefix { 3 } else { 0 };
        let mut end = (start + (MAX_PREVIEW_CHARS - reserve_prefix - 3)).min(total_chars);
        if end == total_chars {
            // No trailing ellipsis needed; we can fit up to MAX_PREVIEW_CHARS - reserve_prefix.
            end = (start + (MAX_PREVIEW_CHARS - reserve_prefix)).min(total_chars);
        }
        (start, end)
    } else {
        // Reserve room for up to two "..." markers (3 chars each).
        let base_budget = MAX_PREVIEW_CHARS.saturating_sub(6);
        let half_ctx = base_budget.saturating_sub(match_char_len) / 2;

        let mut start = if match_char_start <= 20 {
            0
        } else {
            match_char_start.saturating_sub(half_ctx)
        };
        let mut end = if start == 0 {
            (MAX_PREVIEW_CHARS - 3).min(total_chars)
        } else {
            (start + base_budget).min(total_chars)
        };

        if end == total_chars {
            start = total_chars.saturating_sub(MAX_PREVIEW_CHARS - 3);
            if start > 0 && start > match_char_start {
                start = match_char_start;
            }
        }
        if start > 0 && end < total_chars && match_char_end > end {
            end = match_char_end.min(total_chars);
            start = end.saturating_sub(base_budget);
        }
        (start, end)
    };

    let has_prefix = win_char_start > 0;
    let has_suffix = win_char_end < total_chars;

    let win_byte_start = char_idx_to_byte_idx(trimmed, win_char_start);
    let win_byte_end = char_idx_to_byte_idx(trimmed, win_char_end);

    let mut preview = String::with_capacity(
        (if has_prefix { 3 } else { 0 })
            + (win_byte_end - win_byte_start)
            + (if has_suffix { 3 } else { 0 }),
    );
    if has_prefix {
        preview.push_str("...");
    }
    let prefix_bytes = preview.len();
    preview.push_str(&trimmed[win_byte_start..win_byte_end]);
    if has_suffix {
        preview.push_str("...");
    }

    let clamped_start = m_start.clamp(win_byte_start, win_byte_end);
    let clamped_end = m_end.clamp(win_byte_start, win_byte_end).max(clamped_start);
    let p_start = floor_char_boundary(
        &preview,
        (prefix_bytes + (clamped_start - win_byte_start)).min(preview.len()),
    );
    let p_end = ceil_char_boundary(
        &preview,
        (prefix_bytes + (clamped_end - win_byte_start)).min(preview.len()),
    )
    .max(p_start);

    (preview, p_start..p_end)
}

fn char_idx_to_byte_idx(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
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

pub fn build_replace_preview(
    root: &Path,
    options: &ProjectSearchOptions,
    replacement: &str,
) -> Result<ProjectReplacePlan, String> {
    if options.base.query.is_empty() || !root.exists() {
        return Ok(ProjectReplacePlan::default());
    }

    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!options.base.case_sensitive)
        .fixed_strings(!options.base.use_regex)
        .word(options.whole_word)
        .multi_line(false)
        .build(&options.base.query)
        .map_err(|err| err.to_string())?;

    let report = run_project_search_with_progress_ex(root, options, || false, |_, _| {})?;
    let mut plan = ProjectReplacePlan::default();

    for group in report.groups {
        let Ok(bytes) = std::fs::read(&group.path) else {
            continue;
        };
        if bytes.contains(&0)
            && !bytes.starts_with(&[0xFF, 0xFE])
            && !bytes.starts_with(&[0xFE, 0xFF])
        {
            continue;
        }
        let decoded = decode_bytes(&bytes);
        if decoded.lossy {
            continue;
        }
        let (replaced_text, match_count) =
            replace_text_with_matcher(&decoded.text, &matcher, options.base.use_regex, replacement);
        if match_count == 0 || replaced_text == decoded.text {
            continue;
        }
        let preview_lines = build_diff_preview_lines(&decoded.text, &replaced_text, 1);
        plan.total_replacements += match_count;
        plan.files.push(ProjectReplaceFilePlan {
            path: group.path,
            relative_path: group.relative_path,
            match_count,
            encoding: decoded.encoding,
            original_text: decoded.text,
            replaced_text,
            preview_lines,
        });
    }

    Ok(plan)
}

pub fn apply_project_replace(
    plan: &ProjectReplacePlan,
    target_file: Option<&Path>,
) -> io::Result<ProjectReplaceApplyResult> {
    let mut result = ProjectReplaceApplyResult::default();
    for file in &plan.files {
        if let Some(target) = target_file
            && file.path != target
        {
            continue;
        }
        let bytes = encode_raw_str(&file.replaced_text, file.encoding);
        write_bytes_atomic(&file.path, &bytes)?;
        result.files_modified += 1;
        result.replacements_applied += file.match_count;
        result.modified_paths.push(file.path.clone());
    }
    Ok(result)
}

fn replace_text_with_matcher(
    text: &str,
    matcher: &RegexMatcher,
    use_regex: bool,
    replacement: &str,
) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut total_matches = 0usize;
    let bytes = text.as_bytes();
    let mut pos = 0usize;

    while pos < bytes.len() {
        let line_start = pos;
        while pos < bytes.len() && bytes[pos] != b'\n' && bytes[pos] != b'\r' {
            pos += 1;
        }
        let content = &text[line_start..pos];
        let eol_start = pos;
        if pos < bytes.len() {
            if bytes[pos] == b'\r' && pos + 1 < bytes.len() && bytes[pos + 1] == b'\n' {
                pos += 2;
            } else {
                pos += 1;
            }
        }
        let eol = &text[eol_start..pos];

        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let _ = matcher.find_iter(content.as_bytes(), |m| {
            let s = floor_char_boundary(content, m.start().min(content.len()));
            let e = ceil_char_boundary(content, m.end().min(content.len())).max(s);
            ranges.push((s, e));
            true
        });

        if ranges.is_empty() {
            out.push_str(content);
            out.push_str(eol);
            continue;
        }

        let mut cursor = 0usize;
        for (s, e) in ranges {
            if s < cursor {
                continue;
            }
            out.push_str(&content[cursor..s]);
            let matched = &content[s..e];
            if use_regex {
                out.push_str(&expand_regex_replacement(matcher, matched, replacement));
            } else {
                out.push_str(replacement);
            }
            total_matches += 1;
            cursor = e;
        }
        out.push_str(&content[cursor..]);
        out.push_str(eol);
    }

    (out, total_matches)
}

fn build_diff_preview_lines(
    original: &str,
    replaced: &str,
    context_radius: usize,
) -> Vec<ProjectReplacePreviewLine> {
    let diff = TextDiff::from_lines(original, replaced);
    let mut all_lines = Vec::new();
    for group in diff.grouped_ops(context_radius) {
        for op in group {
            for change in diff.iter_changes(&op) {
                let kind = match change.tag() {
                    ChangeTag::Equal => ReplaceDiffLineKind::Context,
                    ChangeTag::Delete => ReplaceDiffLineKind::Delete,
                    ChangeTag::Insert => ReplaceDiffLineKind::Insert,
                };
                let line_text = change
                    .value()
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string();
                all_lines.push(ProjectReplacePreviewLine {
                    kind,
                    old_line: change.old_index(),
                    new_line: change.new_index(),
                    text: line_text,
                });
            }
        }
    }
    all_lines
}
