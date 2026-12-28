use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use lumen_lsp::LocationTarget;

use crate::editor_view::LINE_HEIGHT_LOGICAL;

const PEEK_DEFAULT_H_LOGICAL: f32 = 240.0;
const PEEK_MIN_H_LOGICAL: f32 = 120.0;
const PEEK_HEADER_H_LOGICAL: f32 = 24.0;
const PEEK_ROW_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 2.0;
const PEEK_PAD_X_LOGICAL: f32 = 10.0;
const PEEK_PAD_Y_LOGICAL: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeekMode {
    #[default]
    Definition,
    References,
    Implementation,
    TypeDefinition,
}

impl PeekMode {
    pub fn title_prefix(self) -> &'static str {
        match self {
            Self::Definition => "Peek Definition",
            Self::References => "References",
            Self::Implementation => "Implementations",
            Self::TypeDefinition => "Type Definitions",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekTargetItem {
    pub target: LocationTarget,
    pub label: String,
    pub preview_lines: Vec<String>,
    pub preview_start_line: usize,
}

impl PeekTargetItem {
    pub fn from_location_with_text(
        target: LocationTarget,
        workspace_root: Option<&Path>,
        text: &str,
        context_before: usize,
        context_after: usize,
    ) -> Self {
        let label = format_target_label(&target, workspace_root);
        let all_lines: Vec<&str> = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        let start = target.line.saturating_sub(context_before);
        let end = (target.line + context_after + 1).min(all_lines.len());
        let preview_lines = if start < end {
            all_lines[start..end]
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        } else {
            Vec::new()
        };
        Self {
            target,
            label,
            preview_lines,
            preview_start_line: start,
        }
    }

    pub fn from_location(
        target: LocationTarget,
        workspace_root: Option<&Path>,
        context_before: usize,
        context_after: usize,
    ) -> Self {
        let label = format_target_label(&target, workspace_root);
        let start = target.line.saturating_sub(context_before);
        let end = target.line.saturating_add(context_after + 1);
        let preview_lines = read_line_slice(&target.path, start, end);
        Self {
            target,
            label,
            preview_lines,
            preview_start_line: start,
        }
    }
}

fn format_target_label(target: &LocationTarget, workspace_root: Option<&Path>) -> String {
    let display_path = workspace_root
        .and_then(|root| target.path.strip_prefix(root).ok())
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            target
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| target.path.to_string_lossy().into_owned())
        });
    format!("{display_path}:{}", target.line + 1)
}

fn read_line_slice(path: &Path, start_line: usize, end_line_excl: usize) -> Vec<String> {
    if start_line >= end_line_excl {
        return Vec::new();
    }
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut reader = BufReader::new(file);
    let mut buf = String::new();
    let mut out = Vec::new();
    for line_idx in 0..end_line_excl {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line_idx >= start_line {
            out.push(buf.trim_end_matches(['\r', '\n']).to_string());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeekAction {
    None,
    Redraw,
    JumpToTarget(LocationTarget),
    Closed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PeekWidgetState {
    pub visible: bool,
    pub mode: PeekMode,
    pub anchor_line: usize,
    pub anchor_col: usize,
    pub targets: Vec<PeekTargetItem>,
    pub selected_index: usize,
    pub list_scroll_offset: usize,
    pub preview_scroll_offset: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PeekWidgetLayout {
    pub border_rect_px: [f32; 4],
    pub card_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub header_border_rect_px: [f32; 4],
    pub preview_rect_px: [f32; 4],
    pub preview_bounds_px: [i32; 4],
    pub preview_origin_px: [f32; 2],
    pub target_line_highlight_rect_px: Option<[f32; 4]>,
    pub divider_rect_px: [f32; 4],
    pub list_rect_px: [f32; 4],
    pub list_bounds_px: [i32; 4],
    pub list_first_row_y_px: f32,
    pub selected_row_rect_px: Option<[f32; 4]>,
    pub row_height_px: f32,
    pub preview_line_height_px: f32,
    pub visible_target_rows: usize,
    pub visible_preview_lines: usize,
}

impl PeekWidgetState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible && !self.targets.is_empty()
    }

    pub fn open(
        &mut self,
        mode: PeekMode,
        anchor_line: usize,
        anchor_col: usize,
        targets: Vec<PeekTargetItem>,
    ) {
        if targets.is_empty() {
            self.close();
            return;
        }
        self.visible = true;
        self.mode = mode;
        self.anchor_line = anchor_line;
        self.anchor_col = anchor_col;
        self.targets = targets;
        self.selected_index = 0;
        self.list_scroll_offset = 0;
        self.preview_scroll_offset = 0;
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.targets.clear();
        self.selected_index = 0;
        self.list_scroll_offset = 0;
        self.preview_scroll_offset = 0;
    }

    pub fn title_label(&self) -> String {
        let count = self.targets.len();
        let unit = if count == 1 { "result" } else { "results" };
        format!("{} ({count} {unit})", self.mode.title_prefix())
    }

    pub fn selected_target(&self) -> Option<&PeekTargetItem> {
        self.targets.get(self.selected_index)
    }

    pub fn move_up(&mut self, max_visible_rows: usize) -> PeekAction {
        if self.targets.is_empty() {
            return PeekAction::None;
        }
        if self.selected_index == 0 {
            self.selected_index = self.targets.len() - 1;
        } else {
            self.selected_index -= 1;
        }
        self.preview_scroll_offset = 0;
        self.ensure_selected_visible(max_visible_rows);
        PeekAction::Redraw
    }

    pub fn move_down(&mut self, max_visible_rows: usize) -> PeekAction {
        if self.targets.is_empty() {
            return PeekAction::None;
        }
        self.selected_index = (self.selected_index + 1) % self.targets.len();
        self.preview_scroll_offset = 0;
        self.ensure_selected_visible(max_visible_rows);
        PeekAction::Redraw
    }

    pub fn select_visible_row(
        &mut self,
        visible_row: usize,
        max_visible_rows: usize,
    ) -> PeekAction {
        let idx = self.list_scroll_offset + visible_row;
        if idx >= self.targets.len() {
            return PeekAction::None;
        }
        self.selected_index = idx;
        self.preview_scroll_offset = 0;
        self.ensure_selected_visible(max_visible_rows);
        PeekAction::Redraw
    }

    pub fn scroll_preview(&mut self, delta: isize, max_visible_lines: usize) {
        let total = self
            .selected_target()
            .map(|t| t.preview_lines.len())
            .unwrap_or(0);
        let max_start = total.saturating_sub(max_visible_lines.max(1)) as isize;
        self.preview_scroll_offset =
            (self.preview_scroll_offset as isize + delta).clamp(0, max_start) as usize;
    }

    fn ensure_selected_visible(&mut self, max_visible_rows: usize) {
        let rows = max_visible_rows.max(1);
        if self.selected_index < self.list_scroll_offset {
            self.list_scroll_offset = self.selected_index;
        } else if self.selected_index >= self.list_scroll_offset + rows {
            self.list_scroll_offset = self.selected_index + 1 - rows;
        }
        let max_start = self.targets.len().saturating_sub(rows);
        self.list_scroll_offset = self.list_scroll_offset.min(max_start);
    }

    pub fn handle_enter(&mut self) -> PeekAction {
        let Some(target) = self.selected_target().map(|t| t.target.clone()) else {
            return PeekAction::None;
        };
        self.close();
        PeekAction::JumpToTarget(target)
    }

    pub fn handle_escape(&mut self) -> PeekAction {
        self.close();
        PeekAction::Closed
    }

    pub fn visible_targets(&self, max_rows: usize) -> Vec<(usize, &PeekTargetItem)> {
        if self.targets.is_empty() || max_rows == 0 {
            return Vec::new();
        }
        let start = self.list_scroll_offset.min(self.targets.len() - 1);
        let end = (start + max_rows).min(self.targets.len());
        (start..end).map(|i| (i, &self.targets[i])).collect()
    }

    pub fn visible_preview_lines(&self, max_lines: usize) -> Vec<(usize, &str, bool)> {
        let Some(item) = self.selected_target() else {
            return Vec::new();
        };
        if item.preview_lines.is_empty() || max_lines == 0 {
            return Vec::new();
        }
        let start = self.preview_scroll_offset.min(item.preview_lines.len() - 1);
        let end = (start + max_lines).min(item.preview_lines.len());
        (start..end)
            .map(|i| {
                let doc_line = item.preview_start_line + i;
                let is_target = doc_line == item.target.line;
                (doc_line, item.preview_lines[i].as_str(), is_target)
            })
            .collect()
    }

    /// Computes floating overlay geometry anchored below `anchor_line_rect_px`
    /// inside `pane_editor_rect_px`, keeping uniform `line_height_px` without
    /// perturbing editor line coordinates.
    pub fn layout(
        &self,
        anchor_line_rect_px: [f32; 4],
        pane_editor_rect_px: [f32; 4],
        scale_factor: f32,
    ) -> PeekWidgetLayout {
        let scale = sanitize_scale(scale_factor);
        let pane_x = pane_editor_rect_px[0];
        let pane_y = pane_editor_rect_px[1];
        let pane_w = pane_editor_rect_px[2].max(0.0);
        let pane_h = pane_editor_rect_px[3].max(0.0);
        let pane_bottom = pane_y + pane_h;

        let margin_x = (8.0 * scale).round().min(pane_w * 0.08);
        let margin_y = (4.0 * scale).round();

        let card_x = (pane_x + margin_x).round();
        let card_w = (pane_w - 2.0 * margin_x).max(1.0).round();

        let max_avail_h = (pane_h - 2.0 * margin_y).max(1.0);
        let desired_h = (PEEK_DEFAULT_H_LOGICAL * scale).round();
        let min_h = (PEEK_MIN_H_LOGICAL * scale).round().min(max_avail_h);
        let card_h = desired_h.clamp(min_h, max_avail_h).max(1.0);

        let below_y = anchor_line_rect_px[1] + anchor_line_rect_px[3] + margin_y;
        let above_y = anchor_line_rect_px[1] - card_h - margin_y;
        let card_y = if below_y + card_h <= pane_bottom - margin_y {
            below_y
        } else if above_y >= pane_y + margin_y {
            above_y
        } else {
            below_y
                .min(pane_bottom - card_h - margin_y)
                .max(pane_y + margin_y)
        }
        .round();

        let card_rect_px = [card_x, card_y, card_w, card_h];
        let border_rect_px = [card_x - 1.0, card_y - 1.0, card_w + 2.0, card_h + 2.0];

        let header_h = (PEEK_HEADER_H_LOGICAL * scale).round().min(card_h).max(1.0);
        let header_rect_px = [card_x, card_y, card_w, header_h];
        let header_border_h = if header_h >= 1.0 { 1.0 } else { 0.0 };
        let header_border_rect_px = [
            card_x,
            card_y + (header_h - header_border_h).max(0.0),
            card_w,
            header_border_h,
        ];

        let body_y = card_y + header_h;
        let body_h = (card_y + card_h - body_y).max(0.0);

        let divider_w = if card_w >= 120.0 * scale { 1.0 } else { 0.0 };
        let list_ratio = if card_w >= 260.0 * scale { 0.32 } else { 0.40 };
        let list_w = if divider_w > 0.0 {
            let max_w = ((card_w - divider_w) * 0.5).max(0.0);
            let min_w = (60.0 * scale).min(max_w);
            ((card_w - divider_w) * list_ratio)
                .round()
                .clamp(min_w, max_w)
        } else {
            0.0
        };
        let preview_w = (card_w - divider_w - list_w).max(0.0);

        let preview_rect_px = [card_x, body_y, preview_w, body_h];
        let divider_rect_px = [card_x + preview_w, body_y, divider_w, body_h];
        let list_rect_px = [card_x + preview_w + divider_w, body_y, list_w, body_h];

        let pad_x = (PEEK_PAD_X_LOGICAL * scale).round();
        let pad_y = (PEEK_PAD_Y_LOGICAL * scale).round();
        let preview_line_height_px = LINE_HEIGHT_LOGICAL * scale;
        let row_height_px = (PEEK_ROW_H_LOGICAL * scale).max(1.0);

        let preview_origin_px = [card_x + pad_x, body_y + pad_y];
        let usable_preview_h = (body_h - 2.0 * pad_y).max(0.0);
        let visible_preview_lines = (usable_preview_h / preview_line_height_px).floor() as usize;

        let list_first_row_y_px = body_y + pad_y;
        let usable_list_h = (body_h - pad_y).max(0.0);
        let visible_target_rows = if list_w > 0.0 {
            (usable_list_h / row_height_px).floor() as usize
        } else {
            0
        };

        let target_line_highlight_rect_px = if visible_preview_lines > 0
            && let Some(item) = self.selected_target()
        {
            let target_rel = item
                .target
                .line
                .checked_sub(item.preview_start_line + self.preview_scroll_offset);
            target_rel
                .filter(|&rel| rel < visible_preview_lines)
                .map(|rel| {
                    [
                        preview_rect_px[0],
                        preview_origin_px[1] + rel as f32 * preview_line_height_px,
                        preview_w,
                        preview_line_height_px,
                    ]
                })
        } else {
            None
        };

        let selected_row_rect_px = if list_w > 0.0
            && !self.targets.is_empty()
            && visible_target_rows > 0
            && self.selected_index >= self.list_scroll_offset
            && self.selected_index < self.list_scroll_offset + visible_target_rows
        {
            let rel = self.selected_index - self.list_scroll_offset;
            Some([
                list_rect_px[0],
                list_first_row_y_px + rel as f32 * row_height_px,
                list_w,
                row_height_px,
            ])
        } else {
            None
        };

        PeekWidgetLayout {
            border_rect_px,
            card_rect_px,
            header_rect_px,
            header_border_rect_px,
            preview_rect_px,
            preview_bounds_px: rect_to_bounds(preview_rect_px),
            preview_origin_px,
            target_line_highlight_rect_px,
            divider_rect_px,
            list_rect_px,
            list_bounds_px: rect_to_bounds(list_rect_px),
            list_first_row_y_px,
            selected_row_rect_px,
            row_height_px,
            preview_line_height_px,
            visible_target_rows,
            visible_preview_lines,
        }
    }

    pub fn hit_test_target_row(
        &self,
        layout: &PeekWidgetLayout,
        x_px: f32,
        y_px: f32,
    ) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() || layout.visible_target_rows == 0 {
            return None;
        }
        let [lx, ly, lw, lh] = layout.list_rect_px;
        if lw <= 0.0 || lh <= 0.0 || x_px < lx || x_px >= lx + lw || y_px < ly || y_px >= ly + lh {
            return None;
        }
        let rel = y_px - layout.list_first_row_y_px;
        if rel < 0.0 {
            return None;
        }
        let vis_row = (rel / layout.row_height_px).floor() as usize;
        if vis_row < layout.visible_target_rows
            && self.list_scroll_offset + vis_row < self.targets.len()
        {
            Some(vis_row)
        } else {
            None
        }
    }
}

fn rect_to_bounds(rect: [f32; 4]) -> [i32; 4] {
    let left = rect[0].round() as i32;
    let top = rect[1].round() as i32;
    let right = ((rect[0] + rect[2]).round() as i32).max(left);
    let bottom = ((rect[1] + rect[3]).round() as i32).max(top);
    [left, top, right, bottom]
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.1, 16.0)
    } else {
        1.0
    }
}
