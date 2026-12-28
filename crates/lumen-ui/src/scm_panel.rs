use std::collections::HashSet;

use lumen_core::git::{GitFileStatusKind, GitStatusBadge, git_badge_for_status};
use lumen_core::git_scm::{GitFileEntry, GitStatusReport, GitStatusSection};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics, MONO_CELL_WIDTH_LOGICAL};
use crate::sidebar::{SIDEBAR_PAD_X_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL};

const SCM_PAD_X_LOGICAL: f32 = 8.0;
const SCM_PAD_Y_LOGICAL: f32 = 6.0;
const SCM_ROW_GAP_LOGICAL: f32 = 5.0;
const SCM_BRANCH_BAR_H_LOGICAL: f32 = 24.0;
const SCM_COMMIT_INPUT_H_LOGICAL: f32 = 26.0;
const SCM_COMMIT_BTN_H_LOGICAL: f32 = 24.0;
const SCM_ICON_BTN_W_LOGICAL: f32 = 22.0;
const SCM_ICON_BTN_GAP_LOGICAL: f32 = 2.0;
const SCM_ROW_ACTION_W_LOGICAL: f32 = 20.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceControlHitTarget {
    BranchButton,
    PullButton,
    PushButton,
    RefreshButton,
    CommitInput,
    CommitButton,
    SectionHeader(GitStatusSection),
    SectionActionButton(GitStatusSection),
    FileRow {
        section: GitStatusSection,
        index: usize,
        path: String,
    },
    FilePrimaryAction {
        section: GitStatusSection,
        index: usize,
        path: String,
    },
    FileDiscardAction {
        section: GitStatusSection,
        index: usize,
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceControlRow {
    SectionHeader {
        section: GitStatusSection,
        title: &'static str,
        count: usize,
        collapsed: bool,
    },
    FileEntry {
        section: GitStatusSection,
        index: usize,
        entry: GitFileEntry,
        badge: GitStatusBadge,
    },
}

#[derive(Debug, Clone, Default)]
pub struct SourceControlPanelState {
    commit_message: String,
    cursor_char: usize,
    report: Option<GitStatusReport>,
    rows: Vec<SourceControlRow>,
    collapsed_sections: HashSet<GitStatusSection>,
    selected_row: usize,
    scroll_offset: usize,
    busy: bool,
    status_message: Option<String>,
    commit_input_focused: bool,
}

impl SourceControlPanelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_report(&mut self, report: Option<GitStatusReport>) {
        self.report = report;
        self.rebuild_rows();
    }

    pub fn report(&self) -> Option<&GitStatusReport> {
        self.report.as_ref()
    }

    pub fn rows(&self) -> &[SourceControlRow] {
        &self.rows
    }

    pub fn commit_message(&self) -> &str {
        &self.commit_message
    }

    pub fn cursor_char(&self) -> usize {
        self.cursor_char.min(self.commit_message.chars().count())
    }

    pub fn cursor_byte_offset(&self) -> usize {
        char_to_byte_idx(&self.commit_message, self.cursor_char())
    }

    pub fn set_commit_message(&mut self, message: impl Into<String>) {
        self.commit_message = message.into();
        self.cursor_char = self.commit_message.chars().count();
    }

    pub fn clear_commit_message(&mut self) {
        self.commit_message.clear();
        self.cursor_char = 0;
    }

    pub fn insert_text(&mut self, text: &str) {
        let byte_idx = self.cursor_byte_offset();
        let cleaned: String = text.chars().filter(|&c| c != '\r' && c != '\n').collect();
        if cleaned.is_empty() {
            return;
        }
        self.commit_message.insert_str(byte_idx, &cleaned);
        self.cursor_char += cleaned.chars().count();
    }

    pub fn backspace(&mut self) -> bool {
        let cur = self.cursor_char();
        if cur == 0 {
            return false;
        }
        let start_b = char_to_byte_idx(&self.commit_message, cur - 1);
        let end_b = char_to_byte_idx(&self.commit_message, cur);
        self.commit_message.replace_range(start_b..end_b, "");
        self.cursor_char = cur - 1;
        true
    }

    pub fn delete(&mut self) -> bool {
        let len = self.commit_message.chars().count();
        let cur = self.cursor_char();
        if cur >= len {
            return false;
        }
        let start_b = char_to_byte_idx(&self.commit_message, cur);
        let end_b = char_to_byte_idx(&self.commit_message, cur + 1);
        self.commit_message.replace_range(start_b..end_b, "");
        true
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
        let len = self.commit_message.chars().count();
        let cur = self.cursor_char();
        if cur >= len {
            return false;
        }
        self.cursor_char = cur + 1;
        true
    }

    pub fn move_cursor_home(&mut self) -> bool {
        if self.cursor_char() == 0 {
            return false;
        }
        self.cursor_char = 0;
        true
    }

    pub fn move_cursor_end(&mut self) -> bool {
        let len = self.commit_message.chars().count();
        if self.cursor_char() == len {
            return false;
        }
        self.cursor_char = len;
        true
    }

    pub fn can_commit(&self) -> bool {
        !self.busy
            && !self.commit_message.trim().is_empty()
            && self.report.as_ref().is_some_and(|r| !r.staged.is_empty())
    }

    pub fn is_section_collapsed(&self, section: GitStatusSection) -> bool {
        self.collapsed_sections.contains(&section)
    }

    pub fn toggle_section(&mut self, section: GitStatusSection) {
        if !self.collapsed_sections.insert(section) {
            self.collapsed_sections.remove(&section);
        }
        self.rebuild_rows();
    }

    pub fn selected_row(&self) -> usize {
        self.selected_row
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn select_row(&mut self, index: usize) {
        if self.rows.is_empty() {
            self.selected_row = 0;
        } else {
            self.selected_row = index.min(self.rows.len() - 1);
        }
    }

    pub fn move_up(&mut self) -> bool {
        if self.rows.is_empty() || self.selected_row == 0 {
            return false;
        }
        self.selected_row = self.selected_row.min(self.rows.len() - 1).saturating_sub(1);
        true
    }

    pub fn move_down(&mut self) -> bool {
        if self.rows.is_empty() || self.selected_row + 1 >= self.rows.len() {
            return false;
        }
        self.selected_row += 1;
        true
    }

    pub fn clamp_to_len(&mut self, visible_rows: usize) {
        if self.rows.is_empty() {
            self.selected_row = 0;
            self.scroll_offset = 0;
            return;
        }
        if self.selected_row >= self.rows.len() {
            self.selected_row = self.rows.len() - 1;
        }
        let max_scroll = self.rows.len().saturating_sub(visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    pub fn ensure_selected_visible(&mut self, visible_rows: usize) {
        if self.rows.is_empty() || visible_rows == 0 {
            self.scroll_offset = 0;
            return;
        }
        self.clamp_to_len(visible_rows);
        if self.selected_row < self.scroll_offset {
            self.scroll_offset = self.selected_row;
        } else if self.selected_row >= self.scroll_offset + visible_rows {
            self.scroll_offset = self.selected_row + 1 - visible_rows;
        }
    }

    pub fn scroll_by(&mut self, delta_lines: isize, visible_rows: usize) -> bool {
        if self.rows.is_empty() || visible_rows == 0 {
            return false;
        }
        let max_scroll = self.rows.len().saturating_sub(visible_rows);
        let before = self.scroll_offset.min(max_scroll);
        let next = if delta_lines < 0 {
            before.saturating_sub(delta_lines.unsigned_abs())
        } else {
            before.saturating_add(delta_lines as usize).min(max_scroll)
        };
        self.scroll_offset = next;
        next != before
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn set_status_message(&mut self, msg: Option<String>) {
        self.status_message = msg;
    }

    pub fn status_message(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    pub fn set_commit_input_focused(&mut self, focused: bool) {
        self.commit_input_focused = focused;
    }

    pub fn is_commit_input_focused(&self) -> bool {
        self.commit_input_focused
    }

    pub fn branch_label(&self) -> String {
        let Some(report) = &self.report else {
            return "No repository".to_string();
        };
        let base = match &report.branch {
            Some(b) if !b.is_empty() => b.clone(),
            _ => match &report.head_oid {
                Some(oid) => format!("HEAD ({oid})"),
                None => "HEAD".to_string(),
            },
        };
        match (report.ahead, report.behind) {
            (0, 0) => base,
            (a, 0) => format!("{base} ↑{a}"),
            (0, b) => format!("{base} ↓{b}"),
            (a, b) => format!("{base} ↑{a}↓{b}"),
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(report) = &self.report else {
            self.selected_row = 0;
            self.scroll_offset = 0;
            return;
        };

        let sections: [(GitStatusSection, &'static str, &[GitFileEntry]); 4] = [
            (
                GitStatusSection::Conflicted,
                "Conflicted",
                &report.conflicted,
            ),
            (GitStatusSection::Staged, "Staged Changes", &report.staged),
            (GitStatusSection::Changes, "Changes", &report.changes),
            (GitStatusSection::Untracked, "Untracked", &report.untracked),
        ];

        for (section, title, entries) in sections {
            if entries.is_empty() {
                continue;
            }
            let collapsed = self.collapsed_sections.contains(&section);
            self.rows.push(SourceControlRow::SectionHeader {
                section,
                title,
                count: entries.len(),
                collapsed,
            });
            if !collapsed {
                for (index, entry) in entries.iter().enumerate() {
                    self.rows.push(SourceControlRow::FileEntry {
                        section,
                        index,
                        entry: entry.clone(),
                        badge: git_badge_for_status(entry.kind),
                    });
                }
            }
        }

        if self.rows.is_empty() {
            self.selected_row = 0;
            self.scroll_offset = 0;
        } else if self.selected_row >= self.rows.len() {
            self.selected_row = self.rows.len() - 1;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceControlRowViewKind {
    SectionHeader {
        section: GitStatusSection,
        collapsed: bool,
        count: usize,
    },
    FileEntry {
        section: GitStatusSection,
        index: usize,
        path: String,
        badge: GitStatusBadge,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceControlRowView {
    pub row_index: usize,
    pub kind: SourceControlRowViewKind,
    pub is_selected: bool,
    pub rect_px: [f32; 4],
    pub accent_bar_rect_px: Option<[f32; 4]>,
    pub badge_text: String,
    pub badge_kind: Option<GitFileStatusKind>,
    pub badge_origin_px: [f32; 2],
    pub label_text: String,
    pub label_origin_px: [f32; 2],
    pub label_bounds_px: [i32; 4],
    pub primary_action_rect_px: Option<[f32; 4]>,
    pub primary_action_label: &'static str,
    pub primary_action_origin_px: [f32; 2],
    pub discard_action_rect_px: Option<[f32; 4]>,
    pub discard_action_label: &'static str,
    pub discard_action_origin_px: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceControlPanelLayout {
    pub panel_rect_px: [f32; 4],
    pub branch_button_rect_px: [f32; 4],
    pub branch_text: String,
    pub branch_text_origin_px: [f32; 2],
    pub branch_bounds_px: [i32; 4],
    pub pull_button_rect_px: [f32; 4],
    pub pull_text_origin_px: [f32; 2],
    pub push_button_rect_px: [f32; 4],
    pub push_text_origin_px: [f32; 2],
    pub refresh_button_rect_px: [f32; 4],
    pub refresh_text_origin_px: [f32; 2],
    pub commit_input_border_rect_px: [f32; 4],
    pub commit_input_rect_px: [f32; 4],
    pub commit_input_text: String,
    pub commit_input_is_placeholder: bool,
    pub commit_input_text_origin_px: [f32; 2],
    pub commit_input_bounds_px: [i32; 4],
    pub commit_cursor_rect_px: Option<[f32; 4]>,
    pub commit_button_rect_px: [f32; 4],
    pub commit_button_label: String,
    pub commit_button_enabled: bool,
    pub commit_button_text_origin_px: [f32; 2],
    pub commit_button_bounds_px: [i32; 4],
    pub list_bounds_px: [i32; 4],
    pub empty_message: Option<String>,
    pub empty_message_origin_px: [f32; 2],
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub rows: Vec<SourceControlRowView>,
}

impl SourceControlPanelLayout {
    pub fn max_visible_rows_below_y(metrics: &LayoutMetrics, content_top_y_px: f32) -> usize {
        if !content_top_y_px.is_finite() {
            return 0;
        }
        let scale = sanitize_scale(metrics.scale_factor);
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let header_h_px = (SCM_PAD_Y_LOGICAL
            + SCM_BRANCH_BAR_H_LOGICAL
            + SCM_ROW_GAP_LOGICAL
            + SCM_COMMIT_INPUT_H_LOGICAL
            + SCM_ROW_GAP_LOGICAL
            + SCM_COMMIT_BTN_H_LOGICAL
            + SCM_ROW_GAP_LOGICAL)
            * scale;
        let list_top_y = (top_y_px + header_h_px).min(metrics.editor_bottom_y_px);
        let avail_h_logical = ((metrics.editor_bottom_y_px - list_top_y).max(0.0)) / scale;
        (avail_h_logical / SIDEBAR_ROW_HEIGHT_LOGICAL)
            .floor()
            .max(0.0) as usize
    }

    pub fn compute_below_y(
        state: &SourceControlPanelState,
        metrics: &LayoutMetrics,
        content_top_y_px: f32,
        focused: bool,
    ) -> Option<Self> {
        if !metrics.sidebar_visible
            || metrics.sidebar_w_px <= 0.0
            || metrics.sidebar_rect_px[3] <= 0.0
            || !content_top_y_px.is_finite()
        {
            return None;
        }

        let scale = sanitize_scale(metrics.scale_factor);
        let bar_x = metrics.sidebar_rect_px[0];
        let bar_w = metrics.sidebar_w_px;
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let bottom_y_px = metrics.editor_bottom_y_px;

        let pad_x = (SCM_PAD_X_LOGICAL * scale).round();
        let pad_y = (SCM_PAD_Y_LOGICAL * scale).round();
        let row_gap = (SCM_ROW_GAP_LOGICAL * scale).round();
        let branch_h = (SCM_BRANCH_BAR_H_LOGICAL * scale).round().max(1.0);
        let input_h = (SCM_COMMIT_INPUT_H_LOGICAL * scale).round().max(1.0);
        let commit_btn_h = (SCM_COMMIT_BTN_H_LOGICAL * scale).round().max(1.0);
        let icon_w = (SCM_ICON_BTN_W_LOGICAL * scale).round().max(12.0);
        let icon_gap = (SCM_ICON_BTN_GAP_LOGICAL * scale).round();
        let inner_w = (bar_w - pad_x * 2.0).max(1.0);
        let line_h_px = LINE_HEIGHT_LOGICAL * scale;
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;

        // 1. Branch bar + Pull / Push / Refresh buttons
        let branch_y = top_y_px + pad_y;
        let buttons_total_w =
            (icon_w * 3.0 + icon_gap * 2.0).min((inner_w * 0.6).max(icon_w * 3.0));
        let branch_w = (inner_w - buttons_total_w - icon_gap).max(1.0);
        let branch_button_rect_px = [bar_x + pad_x, branch_y, branch_w, branch_h];
        let branch_v_pad = ((branch_h - line_h_px) * 0.5).max(0.0);
        let branch_text = state.branch_label();
        let branch_text_origin_px = [
            branch_button_rect_px[0] + (4.0 * scale).round(),
            branch_y + branch_v_pad,
        ];
        let branch_bounds_px = rect_to_bounds(branch_button_rect_px);

        let btn_start_x = branch_button_rect_px[0] + branch_w + icon_gap;
        let pull_button_rect_px = [btn_start_x, branch_y, icon_w, branch_h];
        let push_button_rect_px = [btn_start_x + icon_w + icon_gap, branch_y, icon_w, branch_h];
        let refresh_button_rect_px = [
            btn_start_x + (icon_w + icon_gap) * 2.0,
            branch_y,
            icon_w,
            branch_h,
        ];
        let center_char = |rect: [f32; 4]| -> [f32; 2] {
            let x_pad = ((rect[2] - cell_w_px) * 0.5).max(1.0);
            [rect[0] + x_pad, rect[1] + branch_v_pad]
        };
        let pull_text_origin_px = center_char(pull_button_rect_px);
        let push_text_origin_px = center_char(push_button_rect_px);
        let refresh_text_origin_px = center_char(refresh_button_rect_px);

        // 2. Commit message input
        let input_y = (branch_y + branch_h + row_gap).min(bottom_y_px);
        let clamped_input_h = input_h.min((bottom_y_px - input_y).max(0.0));
        let commit_input_border_rect_px = [bar_x + pad_x, input_y, inner_w, clamped_input_h];
        let inset = 1.0_f32.max(scale.round().min(2.0));
        let commit_input_rect_px = [
            commit_input_border_rect_px[0] + inset,
            commit_input_border_rect_px[1] + inset,
            (commit_input_border_rect_px[2] - inset * 2.0).max(0.0),
            (commit_input_border_rect_px[3] - inset * 2.0).max(0.0),
        ];
        let input_v_pad = ((clamped_input_h - line_h_px) * 0.5).max(0.0);
        let commit_input_text_origin_px = [
            commit_input_rect_px[0] + (6.0 * scale).round(),
            input_y + input_v_pad,
        ];
        let commit_input_bounds_px = rect_to_bounds(commit_input_rect_px);
        let (commit_input_text, commit_input_is_placeholder) = if state.commit_message().is_empty()
        {
            ("Commit message...".to_string(), true)
        } else {
            (state.commit_message().to_string(), false)
        };
        let commit_cursor_rect_px = if focused
            && state.is_commit_input_focused()
            && clamped_input_h > 2.0
        {
            let cursor_x = commit_input_text_origin_px[0] + state.cursor_char() as f32 * cell_w_px;
            let cursor_max_x = commit_input_rect_px[0] + commit_input_rect_px[2] - (2.0 * scale);
            let clamped_x = cursor_x.min(cursor_max_x.max(commit_input_text_origin_px[0]));
            let cursor_h = line_h_px.min(commit_input_rect_px[3]).max(1.0);
            Some([
                clamped_x,
                input_y + ((clamped_input_h - cursor_h) * 0.5).max(0.0),
                (1.5 * scale).max(1.0),
                cursor_h,
            ])
        } else {
            None
        };

        // 3. Commit button
        let commit_btn_y = (input_y + clamped_input_h + row_gap).min(bottom_y_px);
        let clamped_commit_btn_h = commit_btn_h.min((bottom_y_px - commit_btn_y).max(0.0));
        let commit_button_rect_px = [bar_x + pad_x, commit_btn_y, inner_w, clamped_commit_btn_h];
        let staged_count = state.report().map_or(0, |r| r.staged.len());
        let commit_button_label = if state.is_busy() {
            "Working...".to_string()
        } else if staged_count > 0 {
            format!("Commit ({staged_count})")
        } else {
            "Commit".to_string()
        };
        let commit_button_enabled = state.can_commit();
        let btn_v_pad = ((clamped_commit_btn_h - line_h_px) * 0.5).max(0.0);
        let label_w = commit_button_label.chars().count() as f32 * cell_w_px;
        let btn_text_x = (commit_button_rect_px[0] + ((inner_w - label_w) * 0.5).max(4.0 * scale))
            .min(commit_button_rect_px[0] + inner_w);
        let commit_button_text_origin_px = [btn_text_x, commit_btn_y + btn_v_pad];
        let commit_button_bounds_px = rect_to_bounds(commit_button_rect_px);

        // 4. List of section headers and changed files
        let list_top_y = (commit_btn_y + clamped_commit_btn_h + row_gap).min(bottom_y_px);
        let list_bounds_px = rect_to_bounds([
            bar_x,
            list_top_y,
            bar_w,
            (bottom_y_px - list_top_y).max(0.0),
        ]);
        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let max_visible_rows = Self::max_visible_rows_below_y(metrics, top_y_px);
        let all_rows = state.rows();
        let (scroll_offset, end_idx) = if max_visible_rows == 0 || all_rows.is_empty() {
            (0, 0)
        } else {
            let max_scroll = all_rows.len().saturating_sub(max_visible_rows);
            let start = state.scroll_offset().min(max_scroll);
            let end = (start + max_visible_rows).min(all_rows.len());
            (start, end)
        };

        let row_pad_x = (SIDEBAR_PAD_X_LOGICAL * scale).round();
        let action_btn_w = (SCM_ROW_ACTION_W_LOGICAL * scale).round().max(14.0);
        let action_gap = (2.0 * scale).round();
        let accent_bar_w = (2.0 * scale).round().max(2.0).min(bar_w);
        let row_v_pad = ((row_height_px - line_h_px) * 0.5).max(0.0);

        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        for (vis_idx, row) in all_rows[scroll_offset..end_idx].iter().enumerate() {
            let row_index = scroll_offset + vis_idx;
            let row_y = list_top_y + vis_idx as f32 * row_height_px;
            let rect_px = [bar_x, row_y, bar_w, row_height_px];
            let is_selected = row_index == state.selected_row();
            let accent_bar_rect_px = if is_selected && focused && !state.is_commit_input_focused() {
                Some([bar_x, row_y, accent_bar_w, row_height_px])
            } else {
                None
            };

            let right_edge = bar_x + bar_w - (4.0 * scale).round();
            let btn_y = row_y;

            match row {
                SourceControlRow::SectionHeader {
                    section,
                    title,
                    count,
                    collapsed,
                } => {
                    let glyph = if *collapsed { "▸" } else { "▾" };
                    let (primary_rect, primary_label, primary_origin) = match section {
                        GitStatusSection::Staged => {
                            let r = [
                                (right_edge - action_btn_w).max(bar_x),
                                btn_y,
                                action_btn_w,
                                row_height_px,
                            ];
                            let ox = r[0] + ((r[2] - cell_w_px) * 0.5).max(1.0);
                            (Some(r), "-", [ox, row_y + row_v_pad])
                        }
                        GitStatusSection::Changes | GitStatusSection::Untracked => {
                            let r = [
                                (right_edge - action_btn_w).max(bar_x),
                                btn_y,
                                action_btn_w,
                                row_height_px,
                            ];
                            let ox = r[0] + ((r[2] - cell_w_px) * 0.5).max(1.0);
                            (Some(r), "+", [ox, row_y + row_v_pad])
                        }
                        GitStatusSection::Conflicted => (None, "", [0.0, 0.0]),
                    };

                    let label_right =
                        primary_rect.map_or(right_edge, |r| (r[0] - action_gap).max(bar_x));
                    let badge_origin = [bar_x + row_pad_x, row_y + row_v_pad];
                    let label_x = badge_origin[0] + cell_w_px * 1.5;
                    let label_bounds = rect_to_bounds([
                        label_x.min(label_right),
                        row_y,
                        (label_right - label_x).max(0.0),
                        row_height_px,
                    ]);

                    rows.push(SourceControlRowView {
                        row_index,
                        kind: SourceControlRowViewKind::SectionHeader {
                            section: *section,
                            collapsed: *collapsed,
                            count: *count,
                        },
                        is_selected,
                        rect_px,
                        accent_bar_rect_px,
                        badge_text: glyph.to_string(),
                        badge_kind: None,
                        badge_origin_px: badge_origin,
                        label_text: format!("{title} ({count})"),
                        label_origin_px: [label_x, row_y + row_v_pad],
                        label_bounds_px: label_bounds,
                        primary_action_rect_px: primary_rect,
                        primary_action_label: primary_label,
                        primary_action_origin_px: primary_origin,
                        discard_action_rect_px: None,
                        discard_action_label: "",
                        discard_action_origin_px: [0.0, 0.0],
                    });
                }
                SourceControlRow::FileEntry {
                    section,
                    index,
                    entry,
                    badge,
                } => {
                    let has_discard = *section != GitStatusSection::Staged;
                    let primary_label = if *section == GitStatusSection::Staged {
                        "-"
                    } else {
                        "+"
                    };

                    let primary_rect = [
                        (right_edge - action_btn_w).max(bar_x),
                        btn_y,
                        action_btn_w,
                        row_height_px,
                    ];
                    let primary_origin = [
                        primary_rect[0] + ((primary_rect[2] - cell_w_px) * 0.5).max(1.0),
                        row_y + row_v_pad,
                    ];

                    let (discard_rect, discard_origin, label_right) = if has_discard {
                        let dr = [
                            (primary_rect[0] - action_gap - action_btn_w).max(bar_x),
                            btn_y,
                            action_btn_w,
                            row_height_px,
                        ];
                        let d_orig = [
                            dr[0] + ((dr[2] - cell_w_px) * 0.5).max(1.0),
                            row_y + row_v_pad,
                        ];
                        (Some(dr), d_orig, (dr[0] - action_gap).max(bar_x))
                    } else {
                        (None, [0.0, 0.0], (primary_rect[0] - action_gap).max(bar_x))
                    };

                    let badge_origin =
                        [bar_x + row_pad_x + (6.0 * scale).round(), row_y + row_v_pad];
                    let label_x = badge_origin[0] + cell_w_px * 2.0;
                    let label_bounds = rect_to_bounds([
                        label_x.min(label_right),
                        row_y,
                        (label_right - label_x).max(0.0),
                        row_height_px,
                    ]);

                    rows.push(SourceControlRowView {
                        row_index,
                        kind: SourceControlRowViewKind::FileEntry {
                            section: *section,
                            index: *index,
                            path: entry.path.clone(),
                            badge: *badge,
                        },
                        is_selected,
                        rect_px,
                        accent_bar_rect_px,
                        badge_text: badge.code.to_string(),
                        badge_kind: Some(badge.kind),
                        badge_origin_px: badge_origin,
                        label_text: entry.path.clone(),
                        label_origin_px: [label_x, row_y + row_v_pad],
                        label_bounds_px: label_bounds,
                        primary_action_rect_px: Some(primary_rect),
                        primary_action_label: primary_label,
                        primary_action_origin_px: primary_origin,
                        discard_action_rect_px: discard_rect,
                        discard_action_label: "↺",
                        discard_action_origin_px: discard_origin,
                    });
                }
            }
        }

        let empty_message = if state.report().is_none() {
            Some("Open a Git repository".to_string())
        } else if all_rows.is_empty() {
            Some("Working tree clean".to_string())
        } else {
            None
        };
        let empty_message_origin_px = [bar_x + row_pad_x, list_top_y + (4.0 * scale).round()];

        Some(Self {
            panel_rect_px: [bar_x, top_y_px, bar_w, (bottom_y_px - top_y_px).max(0.0)],
            branch_button_rect_px,
            branch_text,
            branch_text_origin_px,
            branch_bounds_px,
            pull_button_rect_px,
            pull_text_origin_px,
            push_button_rect_px,
            push_text_origin_px,
            refresh_button_rect_px,
            refresh_text_origin_px,
            commit_input_border_rect_px,
            commit_input_rect_px,
            commit_input_text,
            commit_input_is_placeholder,
            commit_input_text_origin_px,
            commit_input_bounds_px,
            commit_cursor_rect_px,
            commit_button_rect_px,
            commit_button_label,
            commit_button_enabled,
            commit_button_text_origin_px,
            commit_button_bounds_px,
            list_bounds_px,
            empty_message,
            empty_message_origin_px,
            row_height_px,
            max_visible_rows,
            scroll_offset,
            rows,
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<SourceControlHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if rect_contains(self.branch_button_rect_px, x_px, y_px) {
            return Some(SourceControlHitTarget::BranchButton);
        }
        if rect_contains(self.pull_button_rect_px, x_px, y_px) {
            return Some(SourceControlHitTarget::PullButton);
        }
        if rect_contains(self.push_button_rect_px, x_px, y_px) {
            return Some(SourceControlHitTarget::PushButton);
        }
        if rect_contains(self.refresh_button_rect_px, x_px, y_px) {
            return Some(SourceControlHitTarget::RefreshButton);
        }
        if rect_contains(self.commit_input_border_rect_px, x_px, y_px) {
            return Some(SourceControlHitTarget::CommitInput);
        }
        if rect_contains(self.commit_button_rect_px, x_px, y_px) {
            return Some(SourceControlHitTarget::CommitButton);
        }

        for row in &self.rows {
            if let Some(r) = row.primary_action_rect_px
                && rect_contains(r, x_px, y_px)
            {
                return match &row.kind {
                    SourceControlRowViewKind::SectionHeader { section, .. } => {
                        Some(SourceControlHitTarget::SectionActionButton(*section))
                    }
                    SourceControlRowViewKind::FileEntry {
                        section,
                        index,
                        path,
                        ..
                    } => Some(SourceControlHitTarget::FilePrimaryAction {
                        section: *section,
                        index: *index,
                        path: path.clone(),
                    }),
                };
            }
            if let Some(r) = row.discard_action_rect_px
                && rect_contains(r, x_px, y_px)
                && let SourceControlRowViewKind::FileEntry {
                    section,
                    index,
                    path,
                    ..
                } = &row.kind
            {
                return Some(SourceControlHitTarget::FileDiscardAction {
                    section: *section,
                    index: *index,
                    path: path.clone(),
                });
            }
            if rect_contains(row.rect_px, x_px, y_px) {
                return match &row.kind {
                    SourceControlRowViewKind::SectionHeader { section, .. } => {
                        Some(SourceControlHitTarget::SectionHeader(*section))
                    }
                    SourceControlRowViewKind::FileEntry {
                        section,
                        index,
                        path,
                        ..
                    } => Some(SourceControlHitTarget::FileRow {
                        section: *section,
                        index: *index,
                        path: path.clone(),
                    }),
                };
            }
        }

        None
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

fn rect_contains(rect: [f32; 4], x: f32, y: f32) -> bool {
    rect[2] > 0.0
        && rect[3] > 0.0
        && x >= rect[0]
        && x < rect[0] + rect[2]
        && y >= rect[1]
        && y < rect[1] + rect[3]
}

fn rect_to_bounds(rect: [f32; 4]) -> [i32; 4] {
    let left = rect[0].round() as i32;
    let top = rect[1].round() as i32;
    let right = ((rect[0] + rect[2]).round() as i32).max(left);
    let bottom = ((rect[1] + rect[3]).round() as i32).max(top);
    [left, top, right, bottom]
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}
