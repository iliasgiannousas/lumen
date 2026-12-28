use std::path::PathBuf;

use lumen_core::git_diff::{
    DiffHunk, DiffHunkLineKind, SideBySideCellKind, SideBySideRow, compute_hunks,
    compute_side_by_side_diff,
};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL, PaneRect, TOP_PAD_LOGICAL};

const INLINE_CARD_MARGIN_X_LOGICAL: f32 = 12.0;
const INLINE_CARD_MAX_W_LOGICAL: f32 = 720.0;
const INLINE_CARD_MIN_W_LOGICAL: f32 = 180.0;
const INLINE_CARD_HEADER_H_LOGICAL: f32 = 26.0;
const INLINE_CARD_LINE_H_LOGICAL: f32 = 18.0;
const INLINE_CARD_MAX_LINES: usize = 12;
const INLINE_CARD_PAD_X_LOGICAL: f32 = 8.0;
const INLINE_CARD_PAD_Y_LOGICAL: f32 = 4.0;

const SBS_HEADER_H_LOGICAL: f32 = 28.0;
const SBS_SUBHEADER_H_LOGICAL: f32 = 22.0;
const SBS_ROW_H_LOGICAL: f32 = 20.0;
const SBS_GUTTER_W_LOGICAL: f32 = 46.0;
const SBS_BTN_H_LOGICAL: f32 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineHunkDiffAction {
    StageHunk,
    UnstageHunk,
    DiscardHunk,
    PrevHunk,
    NextHunk,
    OpenSideBySide,
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct InlineHunkDiffState {
    pub visible: bool,
    pub pane_id: usize,
    pub file_path: Option<PathBuf>,
    pub rel_path: Option<String>,
    pub is_staged: bool,
    pub anchor_line: usize,
    pub hunks: Vec<DiffHunk>,
    pub active_hunk_idx: usize,
    pub scroll_y: usize,
}

impl InlineHunkDiffState {
    pub fn open(
        &mut self,
        pane_id: usize,
        file_path: Option<PathBuf>,
        rel_path: Option<String>,
        is_staged: bool,
        cursor_line_0based: usize,
        hunks: Vec<DiffHunk>,
    ) -> bool {
        if hunks.is_empty() {
            self.close();
            return false;
        }
        let idx = hunks
            .iter()
            .position(|h| h.contains_new_line(cursor_line_0based))
            .or_else(|| {
                hunks
                    .iter()
                    .position(|h| h.anchor_line_0based() >= cursor_line_0based)
            })
            .unwrap_or(0);
        let anchor_line = hunks[idx].anchor_line_0based();

        self.visible = true;
        self.pane_id = pane_id;
        self.file_path = file_path;
        self.rel_path = rel_path;
        self.is_staged = is_staged;
        self.anchor_line = anchor_line;
        self.hunks = hunks;
        self.active_hunk_idx = idx;
        self.scroll_y = 0;
        true
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.scroll_y = 0;
    }

    pub fn active_hunk(&self) -> Option<&DiffHunk> {
        if !self.visible {
            return None;
        }
        self.hunks.get(self.active_hunk_idx)
    }

    pub fn next_hunk(&mut self) -> bool {
        if !self.visible || self.hunks.is_empty() {
            return false;
        }
        self.active_hunk_idx = (self.active_hunk_idx + 1) % self.hunks.len();
        self.anchor_line = self.hunks[self.active_hunk_idx].anchor_line_0based();
        self.scroll_y = 0;
        true
    }

    pub fn prev_hunk(&mut self) -> bool {
        if !self.visible || self.hunks.is_empty() {
            return false;
        }
        self.active_hunk_idx = if self.active_hunk_idx == 0 {
            self.hunks.len() - 1
        } else {
            self.active_hunk_idx - 1
        };
        self.anchor_line = self.hunks[self.active_hunk_idx].anchor_line_0based();
        self.scroll_y = 0;
        true
    }

    pub fn scroll_by(&mut self, delta_lines: isize, visible_lines: usize) -> bool {
        let Some(hunk) = self.active_hunk() else {
            return false;
        };
        let total = hunk.lines.len();
        if total == 0 || visible_lines == 0 {
            return false;
        }
        let max_scroll = total.saturating_sub(visible_lines);
        let before = self.scroll_y.min(max_scroll);
        let next = if delta_lines < 0 {
            before.saturating_sub(delta_lines.unsigned_abs())
        } else {
            before.saturating_add(delta_lines as usize).min(max_scroll)
        };
        self.scroll_y = next;
        next != before
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineHunkDiffButtonView {
    pub action: InlineHunkDiffAction,
    pub label: &'static str,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineHunkDiffLineView {
    pub kind: DiffHunkLineKind,
    pub rect_px: [f32; 4],
    pub line_num_text: String,
    pub line_num_origin_px: [f32; 2],
    pub prefix: char,
    pub text: String,
    pub text_origin_px: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineHunkDiffLayout {
    pub border_rect_px: [f32; 4],
    pub card_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub header_title: String,
    pub header_title_origin_px: [f32; 2],
    pub header_title_bounds_px: [i32; 4],
    pub buttons: Vec<InlineHunkDiffButtonView>,
    pub content_rect_px: [f32; 4],
    pub content_bounds_px: [i32; 4],
    pub line_height_px: f32,
    pub visible_lines: usize,
    pub scroll_offset: usize,
    pub total_lines: usize,
    pub lines: Vec<InlineHunkDiffLineView>,
}

impl InlineHunkDiffLayout {
    pub fn compute(
        state: &InlineHunkDiffState,
        pane: &PaneRect,
        scroll_y_logical: f32,
        scale_factor: f32,
    ) -> Option<Self> {
        if !state.visible {
            return None;
        }
        let hunk = state.active_hunk()?;
        let [ex, ey, ew, eh] = pane.editor;
        if !ex.is_finite() || !ey.is_finite() || ew <= 12.0 || eh <= 12.0 {
            return None;
        }

        let scale = sanitize_scale(scale_factor);
        let pad_x = (INLINE_CARD_PAD_X_LOGICAL * scale).round();
        let pad_y = (INLINE_CARD_PAD_Y_LOGICAL * scale).round();
        let margin_x = (INLINE_CARD_MARGIN_X_LOGICAL * scale)
            .round()
            .min((ew * 0.1).floor());
        let avail_w = (ew - margin_x * 2.0).max(1.0);
        let card_w = (INLINE_CARD_MAX_W_LOGICAL * scale)
            .min(avail_w)
            .max((INLINE_CARD_MIN_W_LOGICAL * scale).min(avail_w));
        let card_x =
            (pane.text_origin_x_px.max(ex + margin_x)).min((ex + ew - card_w - margin_x).max(ex));

        let header_h = (INLINE_CARD_HEADER_H_LOGICAL * scale).round().max(16.0);
        let line_h = (INLINE_CARD_LINE_H_LOGICAL * scale).round().max(12.0);
        let total_lines = hunk.lines.len();
        let desired_lines = total_lines.clamp(1, INLINE_CARD_MAX_LINES);
        let desired_h = header_h + pad_y * 2.0 + desired_lines as f32 * line_h;

        let scroll = if scroll_y_logical.is_finite() {
            scroll_y_logical.max(0.0)
        } else {
            0.0
        };
        let editor_line_h = LINE_HEIGHT_LOGICAL * scale;
        let target_top_y = ey
            + (TOP_PAD_LOGICAL + state.anchor_line as f32 * LINE_HEIGHT_LOGICAL - scroll) * scale;
        let target_bottom_y = target_top_y + editor_line_h;

        let clamped_below_top = target_bottom_y.clamp(ey, ey + eh);
        let space_below = (ey + eh - clamped_below_top).max(0.0);
        let clamped_above_bottom = target_top_y.clamp(ey, ey + eh);
        let space_above = (clamped_above_bottom - ey).max(0.0);

        let (card_y, max_card_h) = if space_below >= desired_h || space_below >= space_above {
            (clamped_below_top, space_below)
        } else {
            let h = desired_h.min(space_above);
            ((clamped_above_bottom - h).max(ey), space_above)
        };

        let border_w = 1.0_f32.max(scale.round().min(2.0));
        let min_h = (header_h + pad_y * 2.0).min(max_card_h);
        let card_h = desired_h.min(max_card_h).max(min_h);
        if card_h <= 2.0 || card_w <= 2.0 {
            return None;
        }

        let border_rect_px = [card_x, card_y, card_w, card_h];
        let card_rect_px = [
            card_x + border_w,
            card_y + border_w,
            (card_w - border_w * 2.0).max(0.0),
            (card_h - border_w * 2.0).max(0.0),
        ];
        let header_rect_px = [
            card_rect_px[0],
            card_rect_px[1],
            card_rect_px[2],
            header_h.min(card_rect_px[3]),
        ];

        // Header buttons laid out right-to-left so they never overlap the title.
        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
        let btn_specs: &[(&str, InlineHunkDiffAction)] = if state.is_staged {
            &[
                ("×", InlineHunkDiffAction::Close),
                ("Diff", InlineHunkDiffAction::OpenSideBySide),
                ("Next", InlineHunkDiffAction::NextHunk),
                ("Prev", InlineHunkDiffAction::PrevHunk),
                ("Unstage", InlineHunkDiffAction::UnstageHunk),
            ]
        } else {
            &[
                ("×", InlineHunkDiffAction::Close),
                ("Diff", InlineHunkDiffAction::OpenSideBySide),
                ("Next", InlineHunkDiffAction::NextHunk),
                ("Prev", InlineHunkDiffAction::PrevHunk),
                ("Discard", InlineHunkDiffAction::DiscardHunk),
                ("Stage", InlineHunkDiffAction::StageHunk),
            ]
        };

        let btn_gap = (4.0 * scale).round();
        let btn_pad_x = (6.0 * scale).round();
        let btn_h = (header_rect_px[3] - (4.0 * scale).round()).max(12.0);
        let btn_y = header_rect_px[1] + ((header_rect_px[3] - btn_h) * 0.5).max(0.0);
        let btn_v_pad = ((btn_h - line_h) * 0.5).max(0.0);

        let mut cursor_right = header_rect_px[0] + header_rect_px[2] - pad_x;
        let min_btn_left = header_rect_px[0] + pad_x;
        let mut buttons = Vec::with_capacity(btn_specs.len());
        for &(label, action) in btn_specs {
            let label_w = label.chars().count() as f32 * cell_w;
            let btn_w = (label_w + btn_pad_x * 2.0).round();
            let bx = cursor_right - btn_w;
            if bx < min_btn_left && !buttons.is_empty() {
                break;
            }
            let clamped_bx = bx.max(min_btn_left);
            let actual_w = (cursor_right - clamped_bx).max(0.0);
            if actual_w < 8.0 {
                break;
            }
            let rect = [clamped_bx, btn_y, actual_w, btn_h];
            let text_origin = [
                clamped_bx + btn_pad_x.min(actual_w * 0.25),
                btn_y + btn_v_pad,
            ];
            buttons.push(InlineHunkDiffButtonView {
                action,
                label,
                rect_px: rect,
                text_origin_px: text_origin,
                bounds_px: rect_to_bounds(rect),
            });
            cursor_right = clamped_bx - btn_gap;
        }
        buttons.reverse();

        let title_right = buttons
            .first()
            .map_or(header_rect_px[0] + header_rect_px[2] - pad_x, |b| {
                (b.rect_px[0] - btn_gap).max(header_rect_px[0] + pad_x)
            });
        let header_title = format!(
            "{} ({}/{})",
            hunk.header,
            state.active_hunk_idx + 1,
            state.hunks.len()
        );
        let header_title_origin_px = [
            header_rect_px[0] + pad_x,
            header_rect_px[1] + ((header_rect_px[3] - line_h) * 0.5).max(0.0),
        ];
        let header_title_bounds_px = rect_to_bounds([
            header_title_origin_px[0],
            header_rect_px[1],
            (title_right - header_title_origin_px[0]).max(0.0),
            header_rect_px[3],
        ]);

        let content_y = header_rect_px[1] + header_rect_px[3] + pad_y;
        let content_h = (card_rect_px[1] + card_rect_px[3] - pad_y - content_y).max(0.0);
        let content_rect_px = [card_rect_px[0], content_y, card_rect_px[2], content_h];
        let content_bounds_px = rect_to_bounds(content_rect_px);

        let visible_lines = (content_h / line_h).floor().max(0.0) as usize;
        let (scroll_offset, end_idx) = if visible_lines == 0 || total_lines == 0 {
            (0, 0)
        } else {
            let max_scroll = total_lines.saturating_sub(visible_lines);
            let start = state.scroll_y.min(max_scroll);
            let end = (start + visible_lines).min(total_lines);
            (start, end)
        };

        let num_col_w = (5.0 * cell_w).round();
        let line_v_pad = ((line_h - LINE_HEIGHT_LOGICAL * scale).abs() * 0.25).min(2.0 * scale);
        let mut lines = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        for (vis_idx, hunk_line) in hunk.lines[scroll_offset..end_idx].iter().enumerate() {
            let ly = content_y + vis_idx as f32 * line_h;
            let rect_px = [content_rect_px[0], ly, content_rect_px[2], line_h];
            let (prefix, line_num_text) = match hunk_line.kind {
                DiffHunkLineKind::Context => (
                    ' ',
                    hunk_line
                        .new_line
                        .or(hunk_line.old_line)
                        .map_or_else(String::new, |n| n.to_string()),
                ),
                DiffHunkLineKind::Added => (
                    '+',
                    hunk_line
                        .new_line
                        .map_or_else(String::new, |n| n.to_string()),
                ),
                DiffHunkLineKind::Removed => (
                    '-',
                    hunk_line
                        .old_line
                        .map_or_else(String::new, |n| n.to_string()),
                ),
            };
            let line_num_origin_px = [content_rect_px[0] + pad_x, ly + line_v_pad];
            let text_origin_px = [
                content_rect_px[0] + pad_x + num_col_w + (6.0 * scale).round(),
                ly + line_v_pad,
            ];
            lines.push(InlineHunkDiffLineView {
                kind: hunk_line.kind,
                rect_px,
                line_num_text,
                line_num_origin_px,
                prefix,
                text: format!("{prefix}{}", hunk_line.text),
                text_origin_px,
            });
        }

        Some(Self {
            border_rect_px,
            card_rect_px,
            header_rect_px,
            header_title,
            header_title_origin_px,
            header_title_bounds_px,
            buttons,
            content_rect_px,
            content_bounds_px,
            line_height_px: line_h,
            visible_lines,
            scroll_offset,
            total_lines,
            lines,
        })
    }

    pub fn contains(&self, x_px: f32, y_px: f32) -> bool {
        x_px.is_finite() && y_px.is_finite() && rect_contains(self.border_rect_px, x_px, y_px)
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<InlineHunkDiffAction> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for btn in &self.buttons {
            if rect_contains(btn.rect_px, x_px, y_px) {
                return Some(btn.action);
            }
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideBySideDiffHitTarget {
    PrevHunkButton,
    NextHunkButton,
    CloseButton,
    Row(usize),
}

#[derive(Debug, Clone, Default)]
pub struct SideBySideDiffState {
    pub file_path: Option<PathBuf>,
    pub rel_path: String,
    pub left_label: String,
    pub right_label: String,
    pub rows: Vec<SideBySideRow>,
    pub hunks: Vec<DiffHunk>,
    pub added_count: usize,
    pub removed_count: usize,
    pub scroll_y: usize,
    pub scroll_x: f32,
    pub selected_row: usize,
}

impl SideBySideDiffState {
    pub fn from_texts(
        file_path: Option<PathBuf>,
        rel_path: impl Into<String>,
        left_label: impl Into<String>,
        left_text: &str,
        right_label: impl Into<String>,
        right_text: &str,
    ) -> Self {
        let rows = compute_side_by_side_diff(left_text, right_text);
        let hunks = compute_hunks(left_text, right_text, 3);
        let added_count = rows
            .iter()
            .filter(|r| {
                matches!(
                    r.right_kind,
                    SideBySideCellKind::Added | SideBySideCellKind::Modified
                )
            })
            .count();
        let removed_count = rows
            .iter()
            .filter(|r| {
                matches!(
                    r.left_kind,
                    SideBySideCellKind::Removed | SideBySideCellKind::Modified
                )
            })
            .count();

        Self {
            file_path,
            rel_path: rel_path.into(),
            left_label: left_label.into(),
            right_label: right_label.into(),
            rows,
            hunks,
            added_count,
            removed_count,
            scroll_y: 0,
            scroll_x: 0.0,
            selected_row: 0,
        }
    }

    pub fn hunk_row_starts(&self) -> Vec<usize> {
        let mut starts = Vec::new();
        let mut in_change = false;
        for (idx, row) in self.rows.iter().enumerate() {
            let changed = row.left_kind != SideBySideCellKind::Context
                || row.right_kind != SideBySideCellKind::Context;
            if changed && !in_change {
                starts.push(idx);
            }
            in_change = changed;
        }
        starts
    }

    pub fn next_hunk(&mut self) -> Option<usize> {
        let starts = self.hunk_row_starts();
        if starts.is_empty() {
            return None;
        }
        let target = starts
            .iter()
            .copied()
            .find(|&s| s > self.selected_row)
            .unwrap_or(starts[0]);
        self.selected_row = target;
        Some(target)
    }

    pub fn prev_hunk(&mut self) -> Option<usize> {
        let starts = self.hunk_row_starts();
        if starts.is_empty() {
            return None;
        }
        let target = starts
            .iter()
            .copied()
            .rfind(|&s| s < self.selected_row)
            .unwrap_or(*starts.last().unwrap());
        self.selected_row = target;
        Some(target)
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

    pub fn ensure_selected_visible(&mut self, visible_rows: usize) {
        if self.rows.is_empty() || visible_rows == 0 {
            self.scroll_y = 0;
            return;
        }
        self.selected_row = self.selected_row.min(self.rows.len() - 1);
        if self.selected_row < self.scroll_y {
            self.scroll_y = self.selected_row;
        } else if self.selected_row >= self.scroll_y + visible_rows {
            self.scroll_y = self.selected_row + 1 - visible_rows;
        }
    }

    pub fn scroll_by(&mut self, delta_lines: isize, visible_rows: usize) -> bool {
        if self.rows.is_empty() || visible_rows == 0 {
            return false;
        }
        let max_scroll = self.rows.len().saturating_sub(visible_rows);
        let before = self.scroll_y.min(max_scroll);
        let next = if delta_lines < 0 {
            before.saturating_sub(delta_lines.unsigned_abs())
        } else {
            before.saturating_add(delta_lines as usize).min(max_scroll)
        };
        self.scroll_y = next;
        next != before
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SideBySideRowView {
    pub row_index: usize,
    pub is_selected: bool,
    pub row_rect_px: [f32; 4],
    pub left_rect_px: [f32; 4],
    pub left_gutter_rect_px: [f32; 4],
    pub left_line_text: String,
    pub left_line_origin_px: [f32; 2],
    pub left_text: String,
    pub left_text_origin_px: [f32; 2],
    pub left_kind: SideBySideCellKind,
    pub right_rect_px: [f32; 4],
    pub right_gutter_rect_px: [f32; 4],
    pub right_line_text: String,
    pub right_line_origin_px: [f32; 2],
    pub right_text: String,
    pub right_text_origin_px: [f32; 2],
    pub right_kind: SideBySideCellKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SideBySideDiffLayout {
    pub pane_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub title_text: String,
    pub title_origin_px: [f32; 2],
    pub title_bounds_px: [i32; 4],
    pub prev_button_rect_px: [f32; 4],
    pub prev_button_origin_px: [f32; 2],
    pub next_button_rect_px: [f32; 4],
    pub next_button_origin_px: [f32; 2],
    pub close_button_rect_px: [f32; 4],
    pub close_button_origin_px: [f32; 2],
    pub subheader_rect_px: [f32; 4],
    pub left_header_origin_px: [f32; 2],
    pub left_header_bounds_px: [i32; 4],
    pub right_header_origin_px: [f32; 2],
    pub right_header_bounds_px: [i32; 4],
    pub divider_rect_px: [f32; 4],
    pub left_bounds_px: [i32; 4],
    pub right_bounds_px: [i32; 4],
    pub row_height_px: f32,
    pub visible_rows: usize,
    pub scroll_offset: usize,
    pub rows: Vec<SideBySideRowView>,
}

impl SideBySideDiffLayout {
    pub fn compute(
        state: &SideBySideDiffState,
        pane_rect_px: [f32; 4],
        scale_factor: f32,
    ) -> Option<Self> {
        let [px, py, pw, ph] = pane_rect_px;
        if !px.is_finite() || !py.is_finite() || pw <= 4.0 || ph <= 4.0 {
            return None;
        }
        let scale = sanitize_scale(scale_factor);
        let line_h_px = LINE_HEIGHT_LOGICAL * scale;
        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
        let pad_x = (8.0 * scale).round();

        let header_h = (SBS_HEADER_H_LOGICAL * scale).round().min(ph);
        let subheader_h = (SBS_SUBHEADER_H_LOGICAL * scale)
            .round()
            .min((ph - header_h).max(0.0));
        let header_rect_px = [px, py, pw, header_h];
        let subheader_y = py + header_h;
        let subheader_rect_px = [px, subheader_y, pw, subheader_h];

        // Header buttons right-aligned: [Prev] [Next] [×]
        let btn_h = (SBS_BTN_H_LOGICAL * scale).round().min(header_h.max(1.0));
        let btn_y = py + ((header_h - btn_h) * 0.5).max(0.0);
        let btn_gap = (4.0 * scale).round();
        let btn_v_pad = ((btn_h - line_h_px) * 0.5).max(0.0);
        let close_w = (24.0 * scale).round().min(pw * 0.2).max(12.0);
        let nav_w = (44.0 * scale).round().min(pw * 0.22).max(18.0);

        let close_x = (px + pw - pad_x - close_w).max(px);
        let close_button_rect_px = [close_x, btn_y, close_w, btn_h];
        let close_button_origin_px = [
            close_x + ((close_w - cell_w) * 0.5).max(1.0),
            btn_y + btn_v_pad,
        ];

        let next_x = (close_x - btn_gap - nav_w).max(px);
        let next_button_rect_px = [next_x, btn_y, nav_w, btn_h];
        let next_button_origin_px = [
            next_x + ((nav_w - 4.0 * cell_w) * 0.5).max(1.0),
            btn_y + btn_v_pad,
        ];

        let prev_x = (next_x - btn_gap - nav_w).max(px);
        let prev_button_rect_px = [prev_x, btn_y, nav_w, btn_h];
        let prev_button_origin_px = [
            prev_x + ((nav_w - 4.0 * cell_w) * 0.5).max(1.0),
            btn_y + btn_v_pad,
        ];

        let title_text = format!(
            "{}  +{} -{}",
            state.rel_path, state.added_count, state.removed_count
        );
        let title_origin_px = [px + pad_x, py + ((header_h - line_h_px) * 0.5).max(0.0)];
        let title_right = (prev_x - btn_gap).max(title_origin_px[0]);
        let title_bounds_px = rect_to_bounds([
            title_origin_px[0],
            py,
            (title_right - title_origin_px[0]).max(0.0),
            header_h,
        ]);

        // 50/50 split with 1px center divider
        let divider_w = if pw >= 2.0 { 1.0 } else { 0.0 };
        let half_w = ((pw - divider_w) * 0.5).floor().max(0.0);
        let divider_x = px + half_w;
        let right_x = divider_x + divider_w;
        let right_w = (px + pw - right_x).max(0.0);

        let body_y = subheader_y + subheader_h;
        let body_h = (py + ph - body_y).max(0.0);
        let divider_rect_px = [divider_x, subheader_y, divider_w, subheader_h + body_h];

        let sub_v_pad = ((subheader_h - line_h_px) * 0.5).max(0.0);
        let left_header_origin_px = [px + pad_x, subheader_y + sub_v_pad];
        let left_header_bounds_px = rect_to_bounds([px, subheader_y, half_w, subheader_h]);
        let right_header_origin_px = [right_x + pad_x, subheader_y + sub_v_pad];
        let right_header_bounds_px = rect_to_bounds([right_x, subheader_y, right_w, subheader_h]);

        let gutter_w = (SBS_GUTTER_W_LOGICAL * scale)
            .round()
            .min((half_w * 0.35).floor());
        let left_bounds_px = rect_to_bounds([px, body_y, half_w, body_h]);
        let right_bounds_px = rect_to_bounds([right_x, body_y, right_w, body_h]);

        let row_height_px = SBS_ROW_H_LOGICAL * scale;
        let visible_rows = (body_h / row_height_px).floor().max(0.0) as usize;
        let (scroll_offset, end_idx) = if visible_rows == 0 || state.rows.is_empty() {
            (0, 0)
        } else {
            let max_scroll = state.rows.len().saturating_sub(visible_rows);
            let start = state.scroll_y.min(max_scroll);
            let end = (start + visible_rows).min(state.rows.len());
            (start, end)
        };

        let text_pad_x = (6.0 * scale).round();
        let row_v_pad = ((row_height_px - line_h_px) * 0.5).max(0.0);
        let scroll_x_px = if state.scroll_x.is_finite() {
            state.scroll_x.max(0.0) * scale
        } else {
            0.0
        };

        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        for (vis_idx, row) in state.rows[scroll_offset..end_idx].iter().enumerate() {
            let row_index = scroll_offset + vis_idx;
            let ry = body_y + vis_idx as f32 * row_height_px;
            let row_rect_px = [px, ry, pw, row_height_px];
            let left_rect_px = [px, ry, half_w, row_height_px];
            let left_gutter_rect_px = [px, ry, gutter_w, row_height_px];
            let right_rect_px = [right_x, ry, right_w, row_height_px];
            let right_gutter_rect_px = [right_x, ry, gutter_w, row_height_px];

            let left_line_text = row.left_line.map_or_else(String::new, |n| n.to_string());
            let right_line_text = row.right_line.map_or_else(String::new, |n| n.to_string());
            let left_text = row.left_text.clone().unwrap_or_default();
            let right_text = row.right_text.clone().unwrap_or_default();

            rows.push(SideBySideRowView {
                row_index,
                is_selected: row_index == state.selected_row,
                row_rect_px,
                left_rect_px,
                left_gutter_rect_px,
                left_line_text,
                left_line_origin_px: [px + pad_x, ry + row_v_pad],
                left_text,
                left_text_origin_px: [px + gutter_w + text_pad_x - scroll_x_px, ry + row_v_pad],
                left_kind: row.left_kind,
                right_rect_px,
                right_gutter_rect_px,
                right_line_text,
                right_line_origin_px: [right_x + pad_x, ry + row_v_pad],
                right_text,
                right_text_origin_px: [
                    right_x + gutter_w + text_pad_x - scroll_x_px,
                    ry + row_v_pad,
                ],
                right_kind: row.right_kind,
            });
        }

        Some(Self {
            pane_rect_px,
            header_rect_px,
            title_text,
            title_origin_px,
            title_bounds_px,
            prev_button_rect_px,
            prev_button_origin_px,
            next_button_rect_px,
            next_button_origin_px,
            close_button_rect_px,
            close_button_origin_px,
            subheader_rect_px,
            left_header_origin_px,
            left_header_bounds_px,
            right_header_origin_px,
            right_header_bounds_px,
            divider_rect_px,
            left_bounds_px,
            right_bounds_px,
            row_height_px,
            visible_rows,
            scroll_offset,
            rows,
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<SideBySideDiffHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if rect_contains(self.close_button_rect_px, x_px, y_px) {
            return Some(SideBySideDiffHitTarget::CloseButton);
        }
        if rect_contains(self.next_button_rect_px, x_px, y_px) {
            return Some(SideBySideDiffHitTarget::NextHunkButton);
        }
        if rect_contains(self.prev_button_rect_px, x_px, y_px) {
            return Some(SideBySideDiffHitTarget::PrevHunkButton);
        }
        for row in &self.rows {
            if rect_contains(row.row_rect_px, x_px, y_px) {
                return Some(SideBySideDiffHitTarget::Row(row.row_index));
            }
        }
        None
    }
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
