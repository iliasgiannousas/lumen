use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;

use lumen_core::FileSearchGroup;

use crate::editor_view::{
    FocusTarget, LINE_HEIGHT_LOGICAL, LayoutMetrics, MONO_CELL_WIDTH_LOGICAL,
    sanitize_single_line_message,
};
use crate::sidebar::{SIDEBAR_HEADER_HEIGHT_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL};

const SEARCH_PAD_X_LOGICAL: f32 = 8.0;
const SEARCH_PAD_Y_LOGICAL: f32 = 8.0;
const SEARCH_INPUT_HEIGHT_LOGICAL: f32 = 26.0;
const SEARCH_TOGGLE_W_LOGICAL: f32 = 26.0;
const SEARCH_TOGGLE_GAP_LOGICAL: f32 = 4.0;
const SEARCH_ROW_GAP_LOGICAL: f32 = 6.0;
const SEARCH_STATUS_HEIGHT_LOGICAL: f32 = 18.0;
const SEARCH_RESULTS_TOP_GAP_LOGICAL: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarMode {
    #[default]
    Files,
    Search,
    Projects,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SidebarModeSwitcherLayout {
    pub bar_rect_px: [f32; 4],
    pub bottom_border_rect_px: [f32; 4],
    pub files_tab_rect_px: [f32; 4],
    pub search_tab_rect_px: [f32; 4],
    pub projects_tab_rect_px: [f32; 4],
    pub active_underline_rect_px: [f32; 4],
    pub files_text_origin_px: [f32; 2],
    pub search_text_origin_px: [f32; 2],
    pub projects_text_origin_px: [f32; 2],
    pub files_bounds_px: [i32; 4],
    pub search_bounds_px: [i32; 4],
    pub projects_bounds_px: [i32; 4],
    pub bounds_px: [i32; 4],
}

impl SidebarModeSwitcherLayout {
    pub fn compute(metrics: &LayoutMetrics, mode: SidebarMode) -> Option<Self> {
        if !metrics.sidebar_visible
            || metrics.sidebar_w_px <= 0.0
            || metrics.sidebar_rect_px[3] <= 0.0
        {
            return None;
        }

        let scale = sanitize_scale(metrics.scale_factor);
        let bar_x = metrics.sidebar_rect_px[0];
        let bar_y = metrics.sidebar_rect_px[1];
        let bar_w = metrics.sidebar_w_px;
        let header_h_px = (SIDEBAR_HEADER_HEIGHT_LOGICAL * scale)
            .round()
            .max(1.0)
            .min(metrics.sidebar_rect_px[3]);

        let bar_rect_px = [bar_x, bar_y, bar_w, header_h_px];
        let border_h = if header_h_px >= 1.0 { 1.0 } else { header_h_px };
        let bottom_border_rect_px = [
            bar_x,
            bar_y + (header_h_px - border_h).max(0.0),
            bar_w,
            border_h,
        ];

        // Distribute width proportionally to tab label lengths ("Files", "Search", "Projects")
        // with shared padding so all 3 labels fit cleanly at the default 240px sidebar width.
        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
        let label_ws = [5.0 * cell_w, 6.0 * cell_w, 8.0 * cell_w];
        let total_label_w: f32 = label_ws.iter().sum();
        let tab_ws: [f32; 3] = if bar_w >= total_label_w {
            let extra_per_tab = (bar_w - total_label_w) / 3.0;
            let w0 = (label_ws[0] + extra_per_tab).round();
            let w1 = (label_ws[1] + extra_per_tab).round();
            let w2 = (bar_w - w0 - w1).max(0.0);
            [w0, w1, w2]
        } else {
            let w0 = (bar_w * (label_ws[0] / total_label_w)).round();
            let w1 = (bar_w * (label_ws[1] / total_label_w)).round();
            let w2 = (bar_w - w0 - w1).max(0.0);
            [w0, w1, w2]
        };

        let files_tab_rect_px = [bar_x, bar_y, tab_ws[0], header_h_px];
        let search_tab_rect_px = [bar_x + tab_ws[0], bar_y, tab_ws[1], header_h_px];
        let projects_tab_rect_px = [bar_x + tab_ws[0] + tab_ws[1], bar_y, tab_ws[2], header_h_px];

        let underline_h = (2.0 * scale).round().max(2.0).min(header_h_px);
        let active_tab_rect = match mode {
            SidebarMode::Files => files_tab_rect_px,
            SidebarMode::Search => search_tab_rect_px,
            SidebarMode::Projects => projects_tab_rect_px,
        };
        let active_underline_rect_px = [
            active_tab_rect[0],
            bar_y + (header_h_px - underline_h).max(0.0),
            active_tab_rect[2],
            underline_h,
        ];

        let text_y = bar_y + ((header_h_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let center_origin = |rect: [f32; 4], label_w: f32| -> [f32; 2] {
            let pad = ((rect[2] - label_w) * 0.5).max(2.0 * scale).round();
            [(rect[0] + pad).min(rect[0] + rect[2]), text_y]
        };
        let files_text_origin_px = center_origin(files_tab_rect_px, label_ws[0]);
        let search_text_origin_px = center_origin(search_tab_rect_px, label_ws[1]);
        let projects_text_origin_px = center_origin(projects_tab_rect_px, label_ws[2]);

        let tab_bounds = |rect: [f32; 4]| -> [i32; 4] {
            let pad = (2.0 * scale).round();
            let rect_right = rect[0] + rect[2];
            let t_left = (rect[0] + pad).min(rect_right).round() as i32;
            let t_top = rect[1].round() as i32;
            let t_right = ((rect_right - pad).max(rect[0]).round() as i32).max(t_left);
            let t_bottom = ((rect[1] + rect[3]).round() as i32).max(t_top);
            [t_left, t_top, t_right, t_bottom]
        };
        let files_bounds_px = tab_bounds(files_tab_rect_px);
        let search_bounds_px = tab_bounds(search_tab_rect_px);
        let projects_bounds_px = tab_bounds(projects_tab_rect_px);

        let left = bar_x.round() as i32;
        let top = bar_y.round() as i32;
        let right = ((bar_x + bar_w).round() as i32).max(left);
        let bottom = ((bar_y + header_h_px).round() as i32).max(top);

        Some(Self {
            bar_rect_px,
            bottom_border_rect_px,
            files_tab_rect_px,
            search_tab_rect_px,
            projects_tab_rect_px,
            active_underline_rect_px,
            files_text_origin_px,
            search_text_origin_px,
            projects_text_origin_px,
            files_bounds_px,
            search_bounds_px,
            projects_bounds_px,
            bounds_px: [left, top, right, bottom],
        })
    }

    pub fn content_top_y_px(&self) -> f32 {
        self.bar_rect_px[1] + self.bar_rect_px[3]
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<SidebarMode> {
        if rect_contains(self.files_tab_rect_px, x_px, y_px) {
            Some(SidebarMode::Files)
        } else if rect_contains(self.search_tab_rect_px, x_px, y_px) {
            Some(SidebarMode::Search)
        } else if rect_contains(self.projects_tab_rect_px, x_px, y_px) {
            Some(SidebarMode::Projects)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectSearchAction {
    None,
    Redraw,
    TriggerSearch,
    OpenHit {
        path: PathBuf,
        line: usize,
        col_start: usize,
        col_end: usize,
    },
    FocusEditor,
    FocusResults,
    FocusInput,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResultRow {
    FileHeader {
        group_idx: usize,
        relative_path: String,
        match_count: usize,
    },
    Hit {
        group_idx: usize,
        hit_idx: usize,
        path: PathBuf,
        line: usize,
        col_start: usize,
        col_end: usize,
        preview: String,
        preview_match_range: Range<usize>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ProjectSearchPanelState {
    query: String,
    cursor_char: usize,
    case_sensitive: bool,
    use_regex: bool,
    searching: bool,
    generation: u64,
    groups: Vec<FileSearchGroup>,
    rows: Vec<SearchResultRow>,
    collapsed_groups: HashSet<PathBuf>,
    total_matches: usize,
    truncated: bool,
    error: Option<String>,
    selected_row: usize,
    scroll_offset: usize,
}

impl ProjectSearchPanelState {
    pub fn new(case_sensitive: bool, use_regex: bool) -> Self {
        Self {
            query: String::new(),
            cursor_char: 0,
            case_sensitive,
            use_regex,
            searching: false,
            generation: 0,
            groups: Vec::new(),
            rows: Vec::new(),
            collapsed_groups: HashSet::new(),
            total_matches: 0,
            truncated: false,
            error: None,
            selected_row: 0,
            scroll_offset: 0,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn cursor_char(&self) -> usize {
        self.cursor_char.min(self.query.chars().count())
    }

    pub fn cursor_byte_offset(&self) -> usize {
        char_to_byte_idx(&self.query, self.cursor_char())
    }

    pub fn move_cursor_left(&mut self) -> bool {
        let cur = self.cursor_char();
        if cur == 0 {
            return false;
        }
        self.cursor_char = cur - 1;
        true
    }

    pub fn move_cursor_right(&mut self) -> bool {
        let len = self.query.chars().count();
        let cur = self.cursor_char.min(len);
        if cur >= len {
            return false;
        }
        self.cursor_char = cur + 1;
        true
    }

    pub fn move_cursor_home(&mut self) -> bool {
        if self.cursor_char == 0 {
            return false;
        }
        self.cursor_char = 0;
        true
    }

    pub fn move_cursor_end(&mut self) -> bool {
        let len = self.query.chars().count();
        if self.cursor_char == len {
            return false;
        }
        self.cursor_char = len;
        true
    }

    pub fn case_sensitive(&self) -> bool {
        self.case_sensitive
    }

    pub fn use_regex(&self) -> bool {
        self.use_regex
    }

    pub fn is_searching(&self) -> bool {
        self.searching
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn groups(&self) -> &[FileSearchGroup] {
        &self.groups
    }

    pub fn rows(&self) -> &[SearchResultRow] {
        &self.rows
    }

    pub fn total_matches(&self) -> usize {
        self.total_matches
    }

    pub fn files_matched(&self) -> usize {
        self.groups.len()
    }

    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn selected_row(&self) -> usize {
        self.selected_row
    }

    pub fn selected_path(&self) -> Option<&std::path::Path> {
        let row = self.rows.get(self.selected_row)?;
        match row {
            SearchResultRow::FileHeader { group_idx, .. } => {
                self.groups.get(*group_idx).map(|g| g.path.as_path())
            }
            SearchResultRow::Hit { path, .. } => Some(path.as_path()),
        }
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn begin_search(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.groups.clear();
        self.rows.clear();
        self.collapsed_groups.clear();
        self.total_matches = 0;
        self.truncated = false;
        self.error = None;
        self.selected_row = 0;
        self.scroll_offset = 0;
        self.searching = !self.query.is_empty();
        self.generation
    }

    pub fn apply_progress(
        &mut self,
        generation: u64,
        batch_groups: Vec<FileSearchGroup>,
        done: bool,
        truncated: bool,
        error: Option<String>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }

        for group in batch_groups {
            let group_idx = self.groups.len();
            let match_count = group.matches.len();
            self.total_matches += match_count;
            let collapsed = self.collapsed_groups.contains(&group.path);
            self.rows.push(SearchResultRow::FileHeader {
                group_idx,
                relative_path: group.relative_path.clone(),
                match_count,
            });
            if !collapsed {
                for (hit_idx, hit) in group.matches.iter().enumerate() {
                    self.rows.push(SearchResultRow::Hit {
                        group_idx,
                        hit_idx,
                        path: group.path.clone(),
                        line: hit.line,
                        col_start: hit.col_start,
                        col_end: hit.col_end,
                        preview: hit.byte_line_preview.clone(),
                        preview_match_range: hit.preview_match_range.clone(),
                    });
                }
            }
            self.groups.push(group);
        }

        self.truncated |= truncated;
        if let Some(err) = error {
            let single_line = sanitize_single_line_message(&err);
            let collapsed: String = single_line.split_whitespace().collect::<Vec<_>>().join(" ");
            self.error = Some(if collapsed.is_empty() { err } else { collapsed });
        }
        if done {
            self.searching = false;
        }
        if self.rows.is_empty() {
            self.selected_row = 0;
            self.scroll_offset = 0;
        } else if self.selected_row >= self.rows.len() {
            self.selected_row = self.rows.len() - 1;
        }
        true
    }

    pub fn status_label(&self) -> String {
        if let Some(err) = &self.error {
            return err.clone();
        }
        if self.query.is_empty() {
            return "Type to search".to_string();
        }
        if self.searching && self.total_matches == 0 {
            return "Searching...".to_string();
        }
        if self.truncated {
            return format!("{}+ (capped)", self.total_matches);
        }
        if self.total_matches == 0 {
            return "No results".to_string();
        }
        let r_word = if self.total_matches == 1 {
            "result"
        } else {
            "results"
        };
        let f_word = if self.groups.len() == 1 {
            "file"
        } else {
            "files"
        };
        if self.searching {
            format!(
                "{} {} in {} {}...",
                self.total_matches,
                r_word,
                self.groups.len(),
                f_word
            )
        } else {
            format!(
                "{} {} in {} {}",
                self.total_matches,
                r_word,
                self.groups.len(),
                f_word
            )
        }
    }

    pub fn handle_text(&mut self, text: &str) -> ProjectSearchAction {
        let clean: String = text
            .chars()
            .filter(|&ch| {
                ch >= ' '
                    && ch != '\x7f'
                    && !ch.is_control()
                    && ch != '\u{2028}'
                    && ch != '\u{2029}'
            })
            .collect();
        if clean.is_empty() {
            return ProjectSearchAction::None;
        }
        let cur = self.cursor_char();
        let insert_at = char_to_byte_idx(&self.query, cur);
        self.query.insert_str(insert_at, &clean);
        self.cursor_char = cur + clean.chars().count();
        ProjectSearchAction::TriggerSearch
    }

    pub fn handle_backspace(&mut self) -> ProjectSearchAction {
        let cur = self.cursor_char();
        if cur == 0 {
            return ProjectSearchAction::None;
        }
        let start = char_to_byte_idx(&self.query, cur - 1);
        let end = char_to_byte_idx(&self.query, cur);
        self.query.replace_range(start..end, "");
        self.cursor_char = cur - 1;
        ProjectSearchAction::TriggerSearch
    }

    pub fn handle_delete(&mut self) -> ProjectSearchAction {
        let len = self.query.chars().count();
        let cur = self.cursor_char.min(len);
        if cur >= len {
            return ProjectSearchAction::None;
        }
        let start = char_to_byte_idx(&self.query, cur);
        let end = char_to_byte_idx(&self.query, cur + 1);
        self.query.replace_range(start..end, "");
        self.cursor_char = cur;
        ProjectSearchAction::TriggerSearch
    }

    pub fn set_query(&mut self, query: &str) -> ProjectSearchAction {
        let sanitized: String = query
            .chars()
            .filter(|&ch| {
                ch >= ' '
                    && ch != '\x7f'
                    && !ch.is_control()
                    && ch != '\u{2028}'
                    && ch != '\u{2029}'
            })
            .collect();
        if sanitized == self.query {
            return ProjectSearchAction::None;
        }
        self.cursor_char = sanitized.chars().count();
        self.query = sanitized;
        ProjectSearchAction::TriggerSearch
    }

    pub fn clear_query(&mut self) -> ProjectSearchAction {
        if self.query.is_empty() {
            return ProjectSearchAction::None;
        }
        self.query.clear();
        self.cursor_char = 0;
        ProjectSearchAction::TriggerSearch
    }

    pub fn toggle_case_sensitive(&mut self) -> ProjectSearchAction {
        self.case_sensitive = !self.case_sensitive;
        if self.query.is_empty() {
            ProjectSearchAction::Redraw
        } else {
            ProjectSearchAction::TriggerSearch
        }
    }

    pub fn toggle_regex(&mut self) -> ProjectSearchAction {
        self.use_regex = !self.use_regex;
        if self.query.is_empty() {
            ProjectSearchAction::Redraw
        } else {
            ProjectSearchAction::TriggerSearch
        }
    }

    pub fn move_up(&mut self, max_visible_rows: usize) -> ProjectSearchAction {
        if self.rows.is_empty() || self.selected_row == 0 {
            return ProjectSearchAction::None;
        }
        self.selected_row -= 1;
        self.ensure_selected_visible(max_visible_rows);
        ProjectSearchAction::Redraw
    }

    pub fn move_down(&mut self, max_visible_rows: usize) -> ProjectSearchAction {
        if self.rows.is_empty() || self.selected_row + 1 >= self.rows.len() {
            return ProjectSearchAction::None;
        }
        self.selected_row += 1;
        self.ensure_selected_visible(max_visible_rows);
        ProjectSearchAction::Redraw
    }

    pub fn select_row(&mut self, row_idx: usize, max_visible_rows: usize) -> bool {
        if row_idx >= self.rows.len() {
            return false;
        }
        self.selected_row = row_idx;
        self.ensure_selected_visible(max_visible_rows);
        true
    }

    pub fn is_group_collapsed(&self, group_idx: usize) -> bool {
        self.groups
            .get(group_idx)
            .is_some_and(|g| self.collapsed_groups.contains(&g.path))
    }

    pub fn toggle_group_collapsed(&mut self, group_idx: usize) -> bool {
        let Some(path) = self.groups.get(group_idx).map(|g| g.path.clone()) else {
            return false;
        };
        if !self.collapsed_groups.remove(&path) {
            self.collapsed_groups.insert(path);
        }
        self.rebuild_visible_rows(group_idx);
        true
    }

    pub fn set_group_collapsed(&mut self, group_idx: usize, collapsed: bool) -> bool {
        let Some(path) = self.groups.get(group_idx).map(|g| g.path.clone()) else {
            return false;
        };
        let changed = if collapsed {
            self.collapsed_groups.insert(path)
        } else {
            self.collapsed_groups.remove(&path)
        };
        if changed {
            self.rebuild_visible_rows(group_idx);
        }
        changed
    }

    fn rebuild_visible_rows(&mut self, anchor_group_idx: usize) {
        self.rows.clear();
        let mut anchor_row = None;
        for (group_idx, group) in self.groups.iter().enumerate() {
            if group_idx == anchor_group_idx {
                anchor_row = Some(self.rows.len());
            }
            self.rows.push(SearchResultRow::FileHeader {
                group_idx,
                relative_path: group.relative_path.clone(),
                match_count: group.matches.len(),
            });
            if !self.collapsed_groups.contains(&group.path) {
                for (hit_idx, hit) in group.matches.iter().enumerate() {
                    self.rows.push(SearchResultRow::Hit {
                        group_idx,
                        hit_idx,
                        path: group.path.clone(),
                        line: hit.line,
                        col_start: hit.col_start,
                        col_end: hit.col_end,
                        preview: hit.byte_line_preview.clone(),
                        preview_match_range: hit.preview_match_range.clone(),
                    });
                }
            }
        }
        if let Some(row) = anchor_row {
            self.selected_row = row;
        } else if self.rows.is_empty() {
            self.selected_row = 0;
        } else {
            self.selected_row = self.selected_row.min(self.rows.len() - 1);
        }
        if self.scroll_offset >= self.rows.len() {
            self.scroll_offset = self.rows.len().saturating_sub(1);
        }
    }

    pub fn activate_selected(&mut self) -> ProjectSearchAction {
        self.activate_row(self.selected_row)
    }

    pub fn activate_row(&mut self, row_idx: usize) -> ProjectSearchAction {
        if row_idx >= self.rows.len() {
            return ProjectSearchAction::None;
        }
        self.selected_row = row_idx;
        if let Some(SearchResultRow::FileHeader { group_idx, .. }) = self.rows.get(row_idx) {
            let group_idx = *group_idx;
            self.toggle_group_collapsed(group_idx);
            return ProjectSearchAction::Redraw;
        }
        match self.action_for_row(row_idx) {
            ProjectSearchAction::None => ProjectSearchAction::Redraw,
            action => action,
        }
    }

    pub fn selected_header_group_idx(&self) -> Option<usize> {
        match self.rows.get(self.selected_row) {
            Some(SearchResultRow::FileHeader { group_idx, .. }) => Some(*group_idx),
            _ => None,
        }
    }

    fn action_for_row(&self, row_idx: usize) -> ProjectSearchAction {
        match self.rows.get(row_idx) {
            Some(SearchResultRow::Hit {
                path,
                line,
                col_start,
                col_end,
                ..
            }) => ProjectSearchAction::OpenHit {
                path: path.clone(),
                line: *line,
                col_start: *col_start,
                col_end: *col_end,
            },
            _ => ProjectSearchAction::None,
        }
    }

    pub fn scroll_by(&mut self, delta_rows: isize, max_visible_rows: usize) -> bool {
        if max_visible_rows == 0 || self.rows.is_empty() {
            let changed = self.scroll_offset != 0;
            self.scroll_offset = 0;
            return changed;
        }
        let prev = self.scroll_offset;
        let next = if delta_rows < 0 {
            self.scroll_offset.saturating_sub(delta_rows.unsigned_abs())
        } else {
            self.scroll_offset.saturating_add(delta_rows as usize)
        };
        self.scroll_offset = next;
        self.clamp_scroll(max_visible_rows);
        self.scroll_offset != prev
    }

    pub fn clamp_scroll(&mut self, max_visible_rows: usize) {
        if max_visible_rows == 0 || self.rows.is_empty() {
            self.scroll_offset = 0;
        } else {
            let max_scroll = self.rows.len().saturating_sub(max_visible_rows);
            self.scroll_offset = self.scroll_offset.min(max_scroll);
        }
    }

    pub fn ensure_selected_visible(&mut self, max_visible_rows: usize) {
        if max_visible_rows == 0 || self.rows.is_empty() {
            self.scroll_offset = 0;
            return;
        }
        if self.selected_row >= self.rows.len() {
            self.selected_row = self.rows.len() - 1;
        }
        if self.selected_row < self.scroll_offset {
            self.scroll_offset = self.selected_row;
        } else if self.selected_row >= self.scroll_offset + max_visible_rows {
            self.scroll_offset = self.selected_row + 1 - max_visible_rows;
        }
        self.clamp_scroll(max_visible_rows);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectSearchHitTarget {
    Input,
    CaseSensitiveToggle,
    RegexToggle,
    ResultRow(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSearchRowView {
    pub index: usize,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
    pub is_selected: bool,
    pub is_header: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSearchLayout {
    pub panel_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub input_border_rect_px: [f32; 4],
    pub input_rect_px: [f32; 4],
    pub input_text_origin_px: [f32; 2],
    pub input_bounds_px: [i32; 4],
    pub case_toggle_border_rect_px: [f32; 4],
    pub case_toggle_rect_px: [f32; 4],
    pub case_toggle_text_origin_px: [f32; 2],
    pub case_toggle_bounds_px: [i32; 4],
    pub regex_toggle_border_rect_px: [f32; 4],
    pub regex_toggle_rect_px: [f32; 4],
    pub regex_toggle_text_origin_px: [f32; 2],
    pub regex_toggle_bounds_px: [i32; 4],
    pub status_rect_px: [f32; 4],
    pub status_text_origin_px: [f32; 2],
    pub status_bounds_px: [i32; 4],
    pub results_rect_px: [f32; 4],
    pub results_bounds_px: [i32; 4],
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub rows: Vec<ProjectSearchRowView>,
    pub input_focused: bool,
    pub results_focused: bool,
    pub case_sensitive_active: bool,
    pub regex_active: bool,
}

impl ProjectSearchLayout {
    pub fn default_content_top_y_px(metrics: &LayoutMetrics) -> f32 {
        let scale = sanitize_scale(metrics.scale_factor);
        let header_h = (SIDEBAR_HEADER_HEIGHT_LOGICAL * scale)
            .round()
            .max(1.0)
            .min(metrics.sidebar_rect_px[3].max(0.0));
        (metrics.editor_top_y_px + header_h).min(metrics.editor_bottom_y_px)
    }

    pub fn max_visible_rows(metrics: &LayoutMetrics) -> usize {
        Self::max_visible_rows_below_y(metrics, Self::default_content_top_y_px(metrics))
    }

    pub fn max_visible_rows_below_y(metrics: &LayoutMetrics, content_top_y_px: f32) -> usize {
        if !metrics.sidebar_visible || metrics.sidebar_w_px <= 0.0 || !content_top_y_px.is_finite()
        {
            return 0;
        }
        let scale = sanitize_scale(metrics.scale_factor);
        let top_y = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let pad_y = (SEARCH_PAD_Y_LOGICAL * scale).round();
        let input_h = (SEARCH_INPUT_HEIGHT_LOGICAL * scale).round();
        let gap = (SEARCH_ROW_GAP_LOGICAL * scale).round();
        let status_h = (SEARCH_STATUS_HEIGHT_LOGICAL * scale).round();
        let results_top_gap = (SEARCH_RESULTS_TOP_GAP_LOGICAL * scale).round();
        let results_top = (top_y + pad_y + input_h + gap + status_h + results_top_gap)
            .min(metrics.editor_bottom_y_px);
        let avail_px = (metrics.editor_bottom_y_px - results_top).max(0.0);
        let avail_logical = avail_px / scale;
        (avail_logical / SIDEBAR_ROW_HEIGHT_LOGICAL)
            .floor()
            .max(0.0) as usize
    }

    pub fn compute(
        state: &ProjectSearchPanelState,
        metrics: &LayoutMetrics,
        focus: FocusTarget,
    ) -> Option<Self> {
        Self::compute_below_y(
            state,
            metrics,
            Self::default_content_top_y_px(metrics),
            focus,
        )
    }

    pub fn compute_below_y(
        state: &ProjectSearchPanelState,
        metrics: &LayoutMetrics,
        content_top_y_px: f32,
        focus: FocusTarget,
    ) -> Option<Self> {
        if !metrics.sidebar_visible
            || metrics.sidebar_w_px <= 0.0
            || metrics.sidebar_rect_px[3] <= 0.0
            || !content_top_y_px.is_finite()
        {
            return None;
        }

        let scale = sanitize_scale(metrics.scale_factor);
        let top_y = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let bottom_y = metrics.editor_bottom_y_px.max(top_y);
        let sidebar_w = metrics.sidebar_w_px;
        let panel_rect_px = [0.0, top_y, sidebar_w, (bottom_y - top_y).max(0.0)];

        let pad_x = (SEARCH_PAD_X_LOGICAL * scale).round().min(sidebar_w * 0.25);
        let pad_y = (SEARCH_PAD_Y_LOGICAL * scale).round();
        let gap = (SEARCH_ROW_GAP_LOGICAL * scale).round();
        let toggle_gap = (SEARCH_TOGGLE_GAP_LOGICAL * scale).round();
        let results_top_gap = (SEARCH_RESULTS_TOP_GAP_LOGICAL * scale).round();

        let input_y = (top_y + pad_y).min(bottom_y);
        let input_h = (SEARCH_INPUT_HEIGHT_LOGICAL * scale)
            .round()
            .min((bottom_y - input_y).max(0.0));

        let inner_w = (sidebar_w - 2.0 * pad_x).max(0.0);
        let toggle_w = (SEARCH_TOGGLE_W_LOGICAL * scale)
            .round()
            .min((inner_w * 0.25).max(0.0));

        let regex_toggle_x = (sidebar_w - pad_x - toggle_w).max(pad_x);
        let case_toggle_x = (regex_toggle_x - toggle_gap - toggle_w).max(pad_x);
        let input_x = pad_x;
        let input_w = (case_toggle_x - toggle_gap - input_x).max(0.0);

        let input_border_rect_px = [input_x, input_y, input_w, input_h];
        let input_rect_px = inset_1px(input_border_rect_px);
        let input_text_pad = (6.0 * scale).round();
        let input_text_origin_px = [
            (input_x + input_text_pad).min(input_x + input_w),
            input_y + ((input_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
        ];
        let input_bounds_px = make_bounds(
            input_text_origin_px[0],
            input_y,
            (input_x + input_w - input_text_pad).max(input_text_origin_px[0]),
            input_y + input_h,
        );

        let case_toggle_border_rect_px = [case_toggle_x, input_y, toggle_w, input_h];
        let case_toggle_rect_px = inset_1px(case_toggle_border_rect_px);
        let toggle_pad = (4.0 * scale).round();
        let case_toggle_text_origin_px = [
            (case_toggle_x + toggle_pad).min(case_toggle_x + toggle_w),
            input_text_origin_px[1],
        ];
        let case_toggle_bounds_px = make_bounds(
            case_toggle_x,
            input_y,
            case_toggle_x + toggle_w,
            input_y + input_h,
        );

        let regex_toggle_border_rect_px = [regex_toggle_x, input_y, toggle_w, input_h];
        let regex_toggle_rect_px = inset_1px(regex_toggle_border_rect_px);
        let regex_toggle_text_origin_px = [
            (regex_toggle_x + toggle_pad).min(regex_toggle_x + toggle_w),
            input_text_origin_px[1],
        ];
        let regex_toggle_bounds_px = make_bounds(
            regex_toggle_x,
            input_y,
            regex_toggle_x + toggle_w,
            input_y + input_h,
        );

        let status_y = (input_y + input_h + gap).min(bottom_y);
        let status_h = (SEARCH_STATUS_HEIGHT_LOGICAL * scale)
            .round()
            .min((bottom_y - status_y).max(0.0));
        let status_rect_px = [pad_x, status_y, inner_w, status_h];
        let status_text_origin_px = [pad_x, status_y];
        let status_bounds_px = make_bounds(pad_x, status_y, pad_x + inner_w, status_y + status_h);

        let results_top_y = (status_y + status_h + results_top_gap).min(bottom_y);
        let results_h = (bottom_y - results_top_y).max(0.0);
        let results_rect_px = [0.0, results_top_y, sidebar_w, results_h];
        let results_bounds_px = make_bounds(0.0, results_top_y, sidebar_w, bottom_y);

        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let max_visible_rows = ((results_h / scale) / SIDEBAR_ROW_HEIGHT_LOGICAL)
            .floor()
            .max(0.0) as usize;
        let text_v_pad_px = ((row_height_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);

        let all_rows = state.rows();
        let (scroll_offset, end_idx) = if max_visible_rows == 0 || all_rows.is_empty() {
            (0, 0)
        } else {
            let max_scroll = all_rows.len().saturating_sub(max_visible_rows);
            let start = state.scroll_offset().min(max_scroll);
            let end = (start + max_visible_rows).min(all_rows.len());
            (start, end)
        };

        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        for (vis_idx, row) in all_rows[scroll_offset..end_idx].iter().enumerate() {
            let index = scroll_offset + vis_idx;
            let row_y = results_top_y + vis_idx as f32 * row_height_px;
            let is_header = matches!(row, SearchResultRow::FileHeader { .. });
            let indent = if is_header {
                pad_x
            } else {
                pad_x + (10.0 * scale).round()
            };
            let rect_px = [0.0, row_y, sidebar_w, row_height_px];
            let text_x = indent.min(sidebar_w);
            let text_y = row_y + text_v_pad_px;
            let row_bounds = make_bounds(
                text_x,
                row_y,
                (sidebar_w - pad_x).max(text_x),
                (row_y + row_height_px).min(bottom_y),
            );
            rows.push(ProjectSearchRowView {
                index,
                rect_px,
                text_origin_px: [text_x, text_y],
                bounds_px: row_bounds,
                is_selected: index == state.selected_row(),
                is_header,
            });
        }

        Some(Self {
            panel_rect_px,
            border_rect_px: metrics.sidebar_border_rect_px,
            input_border_rect_px,
            input_rect_px,
            input_text_origin_px,
            input_bounds_px,
            case_toggle_border_rect_px,
            case_toggle_rect_px,
            case_toggle_text_origin_px,
            case_toggle_bounds_px,
            regex_toggle_border_rect_px,
            regex_toggle_rect_px,
            regex_toggle_text_origin_px,
            regex_toggle_bounds_px,
            status_rect_px,
            status_text_origin_px,
            status_bounds_px,
            results_rect_px,
            results_bounds_px,
            row_height_px,
            max_visible_rows,
            scroll_offset,
            rows,
            input_focused: focus == FocusTarget::ProjectSearchInput,
            results_focused: focus == FocusTarget::ProjectSearchResults,
            case_sensitive_active: state.case_sensitive(),
            regex_active: state.use_regex(),
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<ProjectSearchHitTarget> {
        if rect_contains(self.input_border_rect_px, x_px, y_px) {
            return Some(ProjectSearchHitTarget::Input);
        }
        if rect_contains(self.case_toggle_border_rect_px, x_px, y_px) {
            return Some(ProjectSearchHitTarget::CaseSensitiveToggle);
        }
        if rect_contains(self.regex_toggle_border_rect_px, x_px, y_px) {
            return Some(ProjectSearchHitTarget::RegexToggle);
        }
        for row in &self.rows {
            if rect_contains(row.rect_px, x_px, y_px) {
                return Some(ProjectSearchHitTarget::ResultRow(row.index));
            }
        }
        None
    }

    pub fn row_at_y(&self, y_px: f32) -> Option<usize> {
        if !y_px.is_finite() {
            return None;
        }
        for row in &self.rows {
            if y_px >= row.rect_px[1] && y_px < row.rect_px[1] + row.rect_px[3] {
                return Some(row.index);
            }
        }
        None
    }
}

fn inset_1px(rect: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = rect;
    if w <= 2.0 || h <= 2.0 {
        [x, y, 0.0, 0.0]
    } else {
        [x + 1.0, y + 1.0, w - 2.0, h - 2.0]
    }
}

fn make_bounds(left: f32, top: f32, right: f32, bottom: f32) -> [i32; 4] {
    let l = left.round() as i32;
    let t = top.round() as i32;
    let r = (right.round() as i32).max(l);
    let b = (bottom.round() as i32).max(t);
    [l, t, r, b]
}

fn rect_contains(rect: [f32; 4], x_px: f32, y_px: f32) -> bool {
    if !x_px.is_finite() || !y_px.is_finite() {
        return false;
    }
    let [rx, ry, rw, rh] = rect;
    rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_movement_and_mid_string_editing() {
        let mut s = ProjectSearchPanelState::new(false, false);
        assert_eq!(s.cursor_char(), 0);
        assert!(!s.move_cursor_left());
        assert!(!s.move_cursor_right());

        assert_eq!(s.handle_text("fobar"), ProjectSearchAction::TriggerSearch);
        assert_eq!(s.query(), "fobar");
        assert_eq!(s.cursor_char(), 5);

        assert!(s.move_cursor_home());
        assert_eq!(s.cursor_char(), 0);
        assert!(s.move_cursor_right());
        assert_eq!(s.cursor_char(), 1);
        assert_eq!(s.handle_text("o"), ProjectSearchAction::TriggerSearch);
        assert_eq!(s.query(), "foobar");
        assert_eq!(s.cursor_char(), 2);

        assert_eq!(s.handle_delete(), ProjectSearchAction::TriggerSearch);
        assert_eq!(s.query(), "fobar");
        assert_eq!(s.cursor_char(), 2);

        assert_eq!(s.handle_backspace(), ProjectSearchAction::TriggerSearch);
        assert_eq!(s.query(), "fbar");
        assert_eq!(s.cursor_char(), 1);

        assert!(s.move_cursor_end());
        assert_eq!(s.cursor_char(), 4);
        assert_eq!(s.handle_delete(), ProjectSearchAction::None);

        assert_eq!(s.clear_query(), ProjectSearchAction::TriggerSearch);
        assert_eq!(s.cursor_char(), 0);
    }
}
