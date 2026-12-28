use std::path::PathBuf;

use lumen_core::recent_workspaces::RecentWorkspaceEntry;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::editor_view::LINE_HEIGHT_LOGICAL;
use crate::palette::{MAX_PALETTE_RESULTS, PaletteMode};

const RW_PAD_X_LOGICAL: f32 = 12.0;
const RW_PAD_Y_LOGICAL: f32 = 8.0;
const RW_INPUT_AREA_LOGICAL: f32 = RW_PAD_Y_LOGICAL + LINE_HEIGHT_LOGICAL + 6.0;
const RW_LIST_TOP_PAD_LOGICAL: f32 = 4.0;
const RW_BOTTOM_PAD_LOGICAL: f32 = 8.0;
const RW_CHROME_LOGICAL: f32 =
    RW_INPUT_AREA_LOGICAL + RW_LIST_TOP_PAD_LOGICAL + RW_BOTTOM_PAD_LOGICAL;
const RW_ACTION_BTN_W_LOGICAL: f32 = 22.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecentWorkspacesAction {
    None,
    Redraw,
    OpenWorkspace(PathBuf),
    TogglePin(PathBuf),
    Remove(PathBuf),
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecentWorkspacesHitTarget {
    Row(usize),
    PinButton(usize),
    RemoveButton(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecentWorkspaceRowView {
    pub index: usize,
    pub entry_index: usize,
    pub path: PathBuf,
    pub name: String,
    pub path_display: String,
    pub display_text: String,
    pub pinned: bool,
    pub exists: bool,
    pub is_selected: bool,
    pub rect_px: [f32; 4],
    pub pin_rect_px: [f32; 4],
    pub remove_rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub text_bounds_px: [i32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecentWorkspacesLayout {
    pub panel_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub divider_rect_px: [f32; 4],
    pub selected_bar_rect_px: Option<[f32; 4]>,
    pub input_text_origin_px: [f32; 2],
    pub input_text_max_w_px: f32,
    pub list_origin_px: [f32; 2],
    pub list_row_height_px: f32,
    pub panel_bounds_px: [i32; 4],
    pub scroll_offset: usize,
    pub max_visible_rows: usize,
    pub rows: Vec<RecentWorkspaceRowView>,
}

impl RecentWorkspacesLayout {
    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<RecentWorkspacesHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for row in &self.rows {
            if rect_contains(row.remove_rect_px, x_px, y_px) {
                return Some(RecentWorkspacesHitTarget::RemoveButton(row.index));
            }
            if rect_contains(row.pin_rect_px, x_px, y_px) {
                return Some(RecentWorkspacesHitTarget::PinButton(row.index));
            }
            if rect_contains(row.rect_px, x_px, y_px) {
                return Some(RecentWorkspacesHitTarget::Row(row.index));
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct RecentWorkspacesState {
    open: bool,
    query: String,
    entries: Vec<RecentWorkspaceEntry>,
    filtered_indices: Vec<usize>,
    selected: usize,
    scroll_offset: usize,
    visible_rows_limit: usize,
}

impl Default for RecentWorkspacesState {
    fn default() -> Self {
        Self::new()
    }
}

impl RecentWorkspacesState {
    pub fn new() -> Self {
        Self {
            open: false,
            query: String::new(),
            entries: Vec::new(),
            filtered_indices: Vec::new(),
            selected: 0,
            scroll_offset: 0,
            visible_rows_limit: MAX_PALETTE_RESULTS,
        }
    }

    pub const fn palette_mode(&self) -> PaletteMode {
        PaletteMode::RecentWorkspaces
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn match_count(&self) -> usize {
        self.filtered_indices.len()
    }

    pub fn open(&mut self, entries: Vec<RecentWorkspaceEntry>) {
        self.open = true;
        self.query.clear();
        self.entries = entries;
        self.selected = 0;
        self.scroll_offset = 0;
        self.refresh_matches();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.filtered_indices.clear();
        self.selected = 0;
        self.scroll_offset = 0;
    }

    pub fn set_entries(&mut self, entries: Vec<RecentWorkspaceEntry>) {
        let prev_selected_path = self.selected_entry().map(|e| e.path.clone());
        self.entries = entries;
        self.refresh_matches();
        if let Some(prev) = prev_selected_path
            && let Some(pos) = self
                .filtered_indices
                .iter()
                .position(|&idx| self.entries[idx].path == prev)
        {
            self.selected = pos;
            self.ensure_selected_in_view(self.visible_rows_limit);
        }
    }

    pub fn filtered_entries(&self) -> Vec<&RecentWorkspaceEntry> {
        self.filtered_indices
            .iter()
            .filter_map(|&idx| self.entries.get(idx))
            .collect()
    }

    pub fn selected_entry(&self) -> Option<&RecentWorkspaceEntry> {
        self.filtered_indices
            .get(self.selected)
            .and_then(|&idx| self.entries.get(idx))
    }

    pub fn set_visible_rows_limit(&mut self, max_rows: usize) {
        self.visible_rows_limit = max_rows.clamp(1, MAX_PALETTE_RESULTS);
        self.ensure_selected_in_view(self.visible_rows_limit);
    }

    pub fn handle_text(&mut self, text: &str) -> RecentWorkspacesAction {
        let clean: String = text
            .chars()
            .filter(|&ch| ch >= ' ' && ch != '\x7f')
            .collect();
        if clean.is_empty() {
            return RecentWorkspacesAction::None;
        }
        self.query.push_str(&clean);
        self.refresh_matches();
        RecentWorkspacesAction::Redraw
    }

    pub fn handle_backspace(&mut self) -> RecentWorkspacesAction {
        if self.query.pop().is_none() {
            return RecentWorkspacesAction::None;
        }
        self.refresh_matches();
        RecentWorkspacesAction::Redraw
    }

    pub fn handle_move_up(&mut self) -> RecentWorkspacesAction {
        if self.filtered_indices.is_empty() {
            return RecentWorkspacesAction::None;
        }
        if self.selected > 0 {
            self.selected -= 1;
            self.ensure_selected_in_view(self.visible_rows_limit);
        }
        RecentWorkspacesAction::Redraw
    }

    pub fn handle_move_down(&mut self) -> RecentWorkspacesAction {
        let count = self.filtered_indices.len();
        if count == 0 {
            return RecentWorkspacesAction::None;
        }
        if self.selected + 1 < count {
            self.selected += 1;
            self.ensure_selected_in_view(self.visible_rows_limit);
        }
        RecentWorkspacesAction::Redraw
    }

    pub fn select_index(&mut self, idx: usize) -> RecentWorkspacesAction {
        if idx >= self.filtered_indices.len() {
            return RecentWorkspacesAction::None;
        }
        self.selected = idx;
        self.ensure_selected_in_view(self.visible_rows_limit);
        RecentWorkspacesAction::Redraw
    }

    pub fn handle_enter(&mut self) -> RecentWorkspacesAction {
        let Some(entry) = self.selected_entry().cloned() else {
            self.close();
            return RecentWorkspacesAction::Closed;
        };
        self.close();
        RecentWorkspacesAction::OpenWorkspace(entry.path)
    }

    pub fn handle_escape(&mut self) -> RecentWorkspacesAction {
        self.close();
        RecentWorkspacesAction::Closed
    }

    pub fn toggle_selected_pin(&mut self) -> RecentWorkspacesAction {
        let Some(entry) = self.selected_entry() else {
            return RecentWorkspacesAction::None;
        };
        RecentWorkspacesAction::TogglePin(entry.path.clone())
    }

    pub fn remove_selected(&mut self) -> RecentWorkspacesAction {
        let Some(entry) = self.selected_entry() else {
            return RecentWorkspacesAction::None;
        };
        RecentWorkspacesAction::Remove(entry.path.clone())
    }

    pub fn trigger_hit(&mut self, target: RecentWorkspacesHitTarget) -> RecentWorkspacesAction {
        match target {
            RecentWorkspacesHitTarget::Row(idx) => {
                if let Some(&entry_idx) = self.filtered_indices.get(idx)
                    && let Some(entry) = self.entries.get(entry_idx).cloned()
                {
                    self.close();
                    return RecentWorkspacesAction::OpenWorkspace(entry.path);
                }
                RecentWorkspacesAction::None
            }
            RecentWorkspacesHitTarget::PinButton(idx) => {
                if let Some(&entry_idx) = self.filtered_indices.get(idx)
                    && let Some(entry) = self.entries.get(entry_idx)
                {
                    return RecentWorkspacesAction::TogglePin(entry.path.clone());
                }
                RecentWorkspacesAction::None
            }
            RecentWorkspacesHitTarget::RemoveButton(idx) => {
                if let Some(&entry_idx) = self.filtered_indices.get(idx)
                    && let Some(entry) = self.entries.get(entry_idx)
                {
                    return RecentWorkspacesAction::Remove(entry.path.clone());
                }
                RecentWorkspacesAction::None
            }
        }
    }

    pub fn max_visible_rows(screen_h_px: f32, scale_factor: f32) -> usize {
        if !screen_h_px.is_finite() || screen_h_px <= 0.0 {
            return 1;
        }
        let scale = sanitize_scale(scale_factor);
        let screen_h_logical = screen_h_px / scale;
        let y_logical = (screen_h_logical * 0.14).max(16.0);
        let available_h = screen_h_logical - y_logical - 16.0;
        let list_h = (available_h - RW_CHROME_LOGICAL).max(0.0);
        let rows = (list_h / LINE_HEIGHT_LOGICAL).floor() as usize;
        rows.clamp(1, MAX_PALETTE_RESULTS)
    }

    pub fn layout(
        &self,
        screen_w_px: f32,
        screen_h_px: f32,
        scale_factor: f32,
    ) -> Option<RecentWorkspacesLayout> {
        if !self.open
            || !screen_w_px.is_finite()
            || !screen_h_px.is_finite()
            || screen_w_px <= 0.0
            || screen_h_px <= 0.0
        {
            return None;
        }

        let scale = sanitize_scale(scale_factor);
        let screen_w_logical = screen_w_px / scale;
        let screen_h_logical = screen_h_px / scale;

        let panel_w_logical = (screen_w_logical * 0.6)
            .clamp(320.0, 680.0)
            .min((screen_w_logical - 24.0).max(160.0))
            .min(screen_w_logical);
        let x_logical = ((screen_w_logical - panel_w_logical) * 0.5).max(0.0);
        let y_logical = (screen_h_logical * 0.14).max(16.0);

        let max_visible_rows = Self::max_visible_rows(screen_h_px, scale);
        let count = self.filtered_indices.len();
        let displayed_rows = if count == 0 {
            1
        } else {
            count.min(max_visible_rows).max(1)
        };
        let panel_h_logical = RW_CHROME_LOGICAL + displayed_rows as f32 * LINE_HEIGHT_LOGICAL;

        let panel_x_px = (x_logical * scale).round();
        let panel_y_px = (y_logical * scale).round();
        let panel_w_px = (panel_w_logical * scale).round().max(1.0);
        let panel_h_px = (panel_h_logical * scale).round().max(1.0);

        let pad_x_px = (RW_PAD_X_LOGICAL * scale).round();
        let pad_y_px = (RW_PAD_Y_LOGICAL * scale).round();
        let divider_y_px = panel_y_px + (RW_INPUT_AREA_LOGICAL * scale).round();
        let list_top_pad_px = (RW_LIST_TOP_PAD_LOGICAL * scale).round();

        let list_origin_x_px = panel_x_px + pad_x_px;
        let list_origin_y_px = divider_y_px + 1.0 + list_top_pad_px;
        let list_row_height_px = LINE_HEIGHT_LOGICAL * scale;

        let scroll_offset = self.effective_scroll_offset(count, max_visible_rows);
        let end_idx = (scroll_offset + max_visible_rows).min(count);

        let selected_bar_rect_px = if count == 0 {
            None
        } else {
            let rel_idx = self
                .selected
                .saturating_sub(scroll_offset)
                .min(displayed_rows - 1);
            let bar_inset_px = (4.0 * scale).round();
            let bar_w_px = (panel_w_px - 2.0 * bar_inset_px).max(1.0);
            let bar_y_px = list_origin_y_px + rel_idx as f32 * list_row_height_px;
            Some([
                panel_x_px + bar_inset_px,
                bar_y_px,
                bar_w_px,
                list_row_height_px,
            ])
        };

        let btn_w = (RW_ACTION_BTN_W_LOGICAL * scale).round().max(14.0);
        let btn_gap = (4.0 * scale).round();
        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));

        for (vis_idx, &entry_idx) in self.filtered_indices[scroll_offset..end_idx]
            .iter()
            .enumerate()
        {
            let index = scroll_offset + vis_idx;
            let entry = &self.entries[entry_idx];
            let exists = entry.exists();
            let row_y = list_origin_y_px + vis_idx as f32 * list_row_height_px;
            let rect_px = [panel_x_px, row_y, panel_w_px, list_row_height_px];

            let remove_x = (panel_x_px + panel_w_px - pad_x_px - btn_w).max(panel_x_px);
            let pin_x = (remove_x - btn_gap - btn_w).max(panel_x_px);
            let remove_rect_px = [remove_x, row_y, btn_w, list_row_height_px];
            let pin_rect_px = [pin_x, row_y, btn_w, list_row_height_px];

            let pin_prefix = if entry.pinned { "★ " } else { "  " };
            let missing_suffix = if exists { "" } else { " (missing)" };
            let path_display = entry.path.to_string_lossy().into_owned();
            let display_text = format!(
                "{pin_prefix}{}{missing_suffix}  —  {path_display}",
                entry.name
            );

            let text_right = (pin_x - btn_gap).max(list_origin_x_px).round() as i32;
            let text_bounds_px = [
                list_origin_x_px.round() as i32,
                row_y.round() as i32,
                text_right,
                (row_y + list_row_height_px).round() as i32,
            ];

            rows.push(RecentWorkspaceRowView {
                index,
                entry_index: entry_idx,
                path: entry.path.clone(),
                name: entry.name.clone(),
                path_display,
                display_text,
                pinned: entry.pinned,
                exists,
                is_selected: index == self.selected,
                rect_px,
                pin_rect_px,
                remove_rect_px,
                text_origin_px: [list_origin_x_px, row_y],
                text_bounds_px,
            });
        }

        Some(RecentWorkspacesLayout {
            panel_rect_px: [panel_x_px, panel_y_px, panel_w_px, panel_h_px],
            border_rect_px: [
                panel_x_px - 1.0,
                panel_y_px - 1.0,
                panel_w_px + 2.0,
                panel_h_px + 2.0,
            ],
            divider_rect_px: [panel_x_px, divider_y_px, panel_w_px, 1.0],
            selected_bar_rect_px,
            input_text_origin_px: [panel_x_px + pad_x_px, panel_y_px + pad_y_px],
            input_text_max_w_px: (panel_w_px - 2.0 * pad_x_px).max(1.0),
            list_origin_px: [list_origin_x_px, list_origin_y_px],
            list_row_height_px,
            panel_bounds_px: [
                panel_x_px.round() as i32,
                panel_y_px.round() as i32,
                (panel_x_px + panel_w_px).round() as i32,
                (panel_y_px + panel_h_px).round() as i32,
            ],
            scroll_offset,
            max_visible_rows,
            rows,
        })
    }

    fn refresh_matches(&mut self) {
        let query = self.query.trim();
        if query.is_empty() {
            self.filtered_indices = (0..self.entries.len()).collect();
        } else {
            let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
            let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
            let mut haystack = Vec::new();
            let mut scored: Vec<(usize, u32)> = Vec::new();
            for (idx, entry) in self.entries.iter().enumerate() {
                let name_hay = Utf32Str::new(&entry.name, &mut haystack);
                let name_score = pattern.score(name_hay, &mut matcher);
                let path_str = entry.path.to_string_lossy();
                let path_hay = Utf32Str::new(&path_str, &mut haystack);
                let path_score = pattern.score(path_hay, &mut matcher);
                if let Some(score) = match (name_score, path_score) {
                    (Some(n), Some(p)) => Some(n.saturating_add(16).max(p)),
                    (Some(n), None) => Some(n.saturating_add(16)),
                    (None, Some(p)) => Some(p),
                    (None, None) => None,
                } {
                    scored.push((idx, score));
                }
            }
            scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            self.filtered_indices = scored.into_iter().map(|(idx, _)| idx).collect();
        }
        self.selected = 0;
        self.scroll_offset = 0;
    }

    fn ensure_selected_in_view(&mut self, max_rows: usize) {
        let count = self.filtered_indices.len();
        if count == 0 || max_rows == 0 {
            self.selected = 0;
            self.scroll_offset = 0;
            return;
        }
        if self.selected >= count {
            self.selected = count - 1;
        }
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset + max_rows {
            self.scroll_offset = self.selected + 1 - max_rows;
        }
        let max_scroll = count.saturating_sub(max_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    fn effective_scroll_offset(&self, count: usize, max_rows: usize) -> usize {
        if count == 0 || max_rows == 0 {
            return 0;
        }
        let max_scroll = count.saturating_sub(max_rows);
        let mut scroll = self.scroll_offset.min(max_scroll);
        if self.selected < scroll {
            scroll = self.selected;
        } else if self.selected >= scroll + max_rows {
            scroll = self.selected + 1 - max_rows;
        }
        scroll.min(max_scroll)
    }
}

fn rect_contains(rect: [f32; 4], x: f32, y: f32) -> bool {
    x >= rect[0] && x < rect[0] + rect[2] && y >= rect[1] && y < rect[1] + rect[3]
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}
