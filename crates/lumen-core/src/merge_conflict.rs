#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    Current,
    Incoming,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRegion {
    pub start_line: usize,
    pub base_line: Option<usize>,
    pub separator_line: usize,
    pub end_line: usize,
    pub current_label: String,
    pub incoming_label: String,
    pub current_text: String,
    pub incoming_text: String,
}

impl ConflictRegion {
    pub fn contains_line(&self, line_0based: usize) -> bool {
        line_0based >= self.start_line && line_0based <= self.end_line
    }
}

fn trim_line_end(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn is_start_marker(line: &str) -> Option<String> {
    let trimmed = trim_line_end(line);
    let rest = trimmed.strip_prefix("<<<<<<<")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim().to_string())
}

fn is_base_marker(line: &str) -> bool {
    let trimmed = trim_line_end(line);
    if let Some(rest) = trimmed.strip_prefix("|||||||") {
        rest.is_empty() || rest.starts_with(char::is_whitespace)
    } else {
        false
    }
}

fn is_separator_marker(line: &str) -> bool {
    trim_line_end(line) == "======="
}

fn is_end_marker(line: &str) -> Option<String> {
    let trimmed = trim_line_end(line);
    let rest = trimmed.strip_prefix(">>>>>>>")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim().to_string())
}

pub fn parse_conflicts(text: &str) -> Vec<ConflictRegion> {
    let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut regions = Vec::new();
    let mut idx = 0usize;

    while idx < raw_lines.len() {
        let Some(current_label) = is_start_marker(raw_lines[idx]) else {
            idx += 1;
            continue;
        };

        let start_line = idx;
        let mut base_line: Option<usize> = None;
        let mut separator_line: Option<usize> = None;
        let mut end_line: Option<usize> = None;
        let mut incoming_label = String::new();

        let mut scan = idx + 1;
        while scan < raw_lines.len() {
            let line = raw_lines[scan];
            if is_start_marker(line).is_some() {
                // Nested or malformed start marker: restart scan from here.
                break;
            }
            if separator_line.is_none() {
                if base_line.is_none() && is_base_marker(line) {
                    base_line = Some(scan);
                } else if is_separator_marker(line) {
                    separator_line = Some(scan);
                }
            } else if let Some(label) = is_end_marker(line) {
                end_line = Some(scan);
                incoming_label = label;
                break;
            }
            scan += 1;
        }

        if let (Some(sep), Some(end)) = (separator_line, end_line) {
            let current_end = base_line.unwrap_or(sep);
            let current_text = join_normalized_lines(&raw_lines[start_line + 1..current_end]);
            let incoming_text = join_normalized_lines(&raw_lines[sep + 1..end]);
            regions.push(ConflictRegion {
                start_line,
                base_line,
                separator_line: sep,
                end_line: end,
                current_label,
                incoming_label,
                current_text,
                incoming_text,
            });
            idx = end + 1;
        } else {
            idx += 1;
        }
    }

    regions
}

fn join_normalized_lines(lines: &[&str]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(trim_line_end(line));
    }
    out
}

pub fn conflict_at_line(conflicts: &[ConflictRegion], line_0based: usize) -> Option<usize> {
    conflicts
        .iter()
        .position(|region| region.contains_line(line_0based))
}

pub fn resolve_conflict(
    text: &str,
    conflict_index: usize,
    choice: ConflictChoice,
) -> Option<String> {
    let conflicts = parse_conflicts(text);
    let region = conflicts.get(conflict_index)?;
    let raw_lines: Vec<&str> = text.split_inclusive('\n').collect();
    if region.end_line >= raw_lines.len() {
        return None;
    }

    let current_end = region.base_line.unwrap_or(region.separator_line);
    let current_slice = &raw_lines[region.start_line + 1..current_end];
    let incoming_slice = &raw_lines[region.separator_line + 1..region.end_line];

    let mut out = String::with_capacity(text.len());
    for line in &raw_lines[..region.start_line] {
        out.push_str(line);
    }
    match choice {
        ConflictChoice::Current => {
            for line in current_slice {
                out.push_str(line);
            }
        }
        ConflictChoice::Incoming => {
            for line in incoming_slice {
                out.push_str(line);
            }
        }
        ConflictChoice::Both => {
            for line in current_slice {
                out.push_str(line);
            }
            for line in incoming_slice {
                out.push_str(line);
            }
        }
    }
    for line in &raw_lines[region.end_line + 1..] {
        out.push_str(line);
    }

    Some(out)
}

pub fn resolve_conflict_at_line(
    text: &str,
    line_0based: usize,
    choice: ConflictChoice,
) -> Option<(String, usize)> {
    let conflicts = parse_conflicts(text);
    let idx = conflict_at_line(&conflicts, line_0based)?;
    let anchor = conflicts[idx].start_line;
    let updated = resolve_conflict(text, idx, choice)?;
    Some((updated, anchor))
}

pub fn next_conflict_line(conflicts: &[ConflictRegion], from_line: usize) -> Option<usize> {
    if conflicts.is_empty() {
        return None;
    }
    conflicts
        .iter()
        .map(|c| c.start_line)
        .find(|&start| start > from_line)
        .or_else(|| conflicts.first().map(|c| c.start_line))
}

pub fn prev_conflict_line(conflicts: &[ConflictRegion], from_line: usize) -> Option<usize> {
    if conflicts.is_empty() {
        return None;
    }
    conflicts
        .iter()
        .map(|c| c.start_line)
        .rfind(|&start| start < from_line)
        .or_else(|| conflicts.last().map(|c| c.start_line))
}
