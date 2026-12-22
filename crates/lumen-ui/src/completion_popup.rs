use lumen_core::BufferId;
use lumen_lsp::CompletionCandidate;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

pub const MAX_VISIBLE_COMPLETION_ROWS: usize = 10;
const POPUP_PAD_X_LOGICAL: f32 = 8.0;
const POPUP_PAD_Y_LOGICAL: f32 = 4.0;
const POPUP_ROW_HEIGHT_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 2.0;
const POPUP_MIN_W_LOGICAL: f32 = 240.0;
const POPUP_MAX_W_LOGICAL: f32 = 560.0;

#[derive(Debug, Clone, Default)]
pub struct CompletionPopupState {
    pub visible: bool,
    pub generation: u64,
    pub buffer_id: Option<BufferId>,
    pub pane_id: usize,
    pub trigger_origin: (usize, u32),
    pub raw_items: Vec<CompletionCandidate>,
    pub filtered_indices: Vec<usize>,
    pub selected_index: usize,
    pub scroll_offset: usize,
    pub is_incomplete: bool,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompletionPopupLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub panel_bounds_px: [i32; 4],
    pub row_height_px: f32,
    pub first_row_y_px: f32,
    pub row_origin_x_px: f32,
    pub row_width_px: f32,
    pub visible_rows: usize,
    pub window_start: usize,
    pub active_row_rect_px: Option<[f32; 4]>,
    pub active_bar_rect_px: Option<[f32; 4]>,
    pub detail_max_w_px: f32,
}

pub fn compute_popup_layout(
    row_count: usize,
    max_chars: usize,
    active_row: Option<usize>,
    window_start: usize,
    caret_rect_px: [f32; 4],
    pane_editor_rect_px: [f32; 4],
    scale: f32,
) -> CompletionPopupLayout {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let rows = row_count.clamp(1, MAX_VISIBLE_COMPLETION_ROWS);
    let max_w_logical = POPUP_MAX_W_LOGICAL
        .min(((pane_editor_rect_px[2] - 8.0 * scale) / scale).max(POPUP_MIN_W_LOGICAL));
    let width_logical = ((max_chars.max(16) as f32 * MONO_CELL_WIDTH_LOGICAL)
        + POPUP_PAD_X_LOGICAL * 2.0)
        .clamp(POPUP_MIN_W_LOGICAL, max_w_logical);
    let height_logical = rows as f32 * POPUP_ROW_HEIGHT_LOGICAL + POPUP_PAD_Y_LOGICAL * 2.0;
    let w = width_logical * scale;
    let h = height_logical * scale;
    let pane_left = pane_editor_rect_px[0];
    let pane_top = pane_editor_rect_px[1];
    let pane_right = pane_editor_rect_px[0] + pane_editor_rect_px[2];
    let pane_bottom = pane_editor_rect_px[1] + pane_editor_rect_px[3];
    let margin = 4.0 * scale;

    let x = caret_rect_px[0]
        .min(pane_right - w - margin)
        .max(pane_left + margin);
    let below_y = caret_rect_px[1] + caret_rect_px[3] + 2.0 * scale;
    let above_y = caret_rect_px[1] - h - 2.0 * scale;
    let y = if below_y + h <= pane_bottom - margin {
        below_y
    } else if above_y >= pane_top + margin {
        above_y
    } else {
        below_y.min(pane_bottom - h - margin).max(pane_top + margin)
    };

    let panel_rect_px = [x.round(), y.round(), w.round().max(1.0), h.round().max(1.0)];
    let border_rect_px = panel_rect_px;
    let row_h = POPUP_ROW_HEIGHT_LOGICAL * scale;
    let row_origin_x = panel_rect_px[0] + 2.0 * scale;
    let row_width = (panel_rect_px[2] - 4.0 * scale).max(1.0);
    let first_row_y = panel_rect_px[1] + POPUP_PAD_Y_LOGICAL * scale;
    let visible_rows = rows;
    let active_row_rect_px = active_row.filter(|r| *r < visible_rows).map(|row| {
        [
            row_origin_x,
            first_row_y + row as f32 * row_h,
            row_width,
            row_h,
        ]
    });
    let active_bar_rect_px = active_row_rect_px.map(|r| [r[0], r[1], 2.0 * scale, r[3]]);
    let detail_max_w_px = (panel_rect_px[2] - POPUP_PAD_X_LOGICAL * 2.0 * scale).max(1.0) * 0.45;

    CompletionPopupLayout {
        border_rect_px,
        panel_rect_px,
        panel_bounds_px: [
            border_rect_px[0].round() as i32,
            border_rect_px[1].round() as i32,
            (border_rect_px[0] + border_rect_px[2]).round() as i32,
            (border_rect_px[1] + border_rect_px[3]).round() as i32,
        ],
        row_height_px: row_h,
        first_row_y_px: first_row_y,
        row_origin_x_px: row_origin_x + POPUP_PAD_X_LOGICAL * scale,
        row_width_px: row_width - POPUP_PAD_X_LOGICAL * scale,
        visible_rows,
        window_start,
        active_row_rect_px,
        active_bar_rect_px,
        detail_max_w_px,
    }
}

impl CompletionPopupState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        trigger_origin: (usize, u32),
        items: Vec<CompletionCandidate>,
        is_incomplete: bool,
        query: &str,
    ) {
        self.visible = !items.is_empty();
        self.generation = generation;
        self.buffer_id = Some(buffer_id);
        self.pane_id = pane_id;
        self.trigger_origin = trigger_origin;
        self.raw_items = items;
        self.is_incomplete = is_incomplete;
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.query.clear();
        self.set_query(query);
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.buffer_id = None;
        self.raw_items.clear();
        self.filtered_indices.clear();
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.is_incomplete = false;
        self.query.clear();
        self.generation = 0;
    }

    pub fn set_query(&mut self, query: &str) {
        self.query.clear();
        self.query.push_str(query);
        self.refilter();
    }

    pub fn refilter(&mut self) {
        let query = self.query.trim();
        if query.is_empty() {
            self.filtered_indices = (0..self.raw_items.len()).collect();
        } else {
            let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
            let mut matcher = Matcher::new(Config::DEFAULT);
            let mut haystack = Vec::new();
            let mut scored: Vec<(usize, u32, usize)> = Vec::new();
            for (idx, item) in self.raw_items.iter().enumerate() {
                let text = if item.filter_text.is_empty() {
                    item.label.as_str()
                } else {
                    item.filter_text.as_str()
                };
                let hay = Utf32Str::new(text, &mut haystack);
                if let Some(score) = pattern.score(hay, &mut matcher) {
                    scored.push((idx, score, idx));
                }
            }
            scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
            self.filtered_indices = scored.into_iter().map(|(idx, _, _)| idx).collect();
        }
        if self.filtered_indices.is_empty() {
            self.selected_index = 0;
        } else {
            self.selected_index = self.selected_index.min(self.filtered_indices.len() - 1);
        }
        self.clamp_window();
    }

    pub fn move_up(&mut self) {
        let len = self.filtered_indices.len();
        if len == 0 {
            return;
        }
        if self.selected_index == 0 {
            self.selected_index = len - 1;
        } else {
            self.selected_index -= 1;
        }
        self.ensure_selected_visible();
    }

    pub fn move_down(&mut self) {
        let len = self.filtered_indices.len();
        if len == 0 {
            return;
        }
        self.selected_index = (self.selected_index + 1) % len;
        self.ensure_selected_visible();
    }

    pub fn ensure_selected_visible(&mut self) {
        let rows = MAX_VISIBLE_COMPLETION_ROWS;
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + rows {
            self.scroll_offset = self.selected_index + 1 - rows;
        }
        self.clamp_window();
    }

    pub fn clamp_window(&mut self) {
        let len = self.filtered_indices.len();
        let max_start = len.saturating_sub(MAX_VISIBLE_COMPLETION_ROWS);
        self.scroll_offset = self.scroll_offset.min(max_start);
    }

    pub fn scroll_by(&mut self, delta_rows: isize) {
        let len = self.filtered_indices.len();
        let max_start = len.saturating_sub(MAX_VISIBLE_COMPLETION_ROWS) as isize;
        self.scroll_offset =
            (self.scroll_offset as isize + delta_rows).clamp(0, max_start) as usize;
    }

    pub fn window_start(&self) -> usize {
        self.scroll_offset.min(self.filtered_indices.len())
    }

    pub fn visible_indices(&self) -> &[usize] {
        let start = self.window_start();
        let end = (start + MAX_VISIBLE_COMPLETION_ROWS).min(self.filtered_indices.len());
        &self.filtered_indices[start..end]
    }

    pub fn visible_raw_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.visible_indices().iter().copied()
    }

    pub fn selected_raw_index(&self) -> Option<usize> {
        self.filtered_indices.get(self.selected_index).copied()
    }

    pub fn selected_item(&self) -> Option<&CompletionCandidate> {
        self.selected_raw_index()
            .and_then(|idx| self.raw_items.get(idx))
    }

    pub fn select_visible_row(&mut self, visible_row: usize) -> Option<&CompletionCandidate> {
        let idx = self.visible_indices().get(visible_row).copied()?;
        if let Some(pos) = self.filtered_indices.iter().position(|&raw| raw == idx) {
            self.selected_index = pos;
        }
        self.raw_items.get(idx)
    }

    pub fn layout(
        &self,
        caret_rect_px: [f32; 4],
        pane_editor_rect_px: [f32; 4],
        scale: f32,
    ) -> CompletionPopupLayout {
        let mut max_chars = 16usize;
        for raw_idx in self.visible_indices() {
            if let Some(item) = self.raw_items.get(*raw_idx) {
                let label_len = item.label.chars().count();
                let detail_len = item.detail.chars().count();
                max_chars = max_chars
                    .max(2 + 1 + label_len + if detail_len > 0 { 2 + detail_len } else { 0 });
            }
        }
        compute_popup_layout(
            self.visible_indices()
                .len()
                .clamp(1, MAX_VISIBLE_COMPLETION_ROWS),
            max_chars,
            (self.selected_index >= self.window_start())
                .then_some(self.selected_index - self.window_start()),
            self.window_start(),
            caret_rect_px,
            pane_editor_rect_px,
            scale,
        )
    }

    pub fn hit_test_row(
        &self,
        layout: &CompletionPopupLayout,
        x_px: f32,
        y_px: f32,
    ) -> Option<usize> {
        if x_px < layout.panel_rect_px[0]
            || x_px >= layout.panel_rect_px[0] + layout.panel_rect_px[2]
            || y_px < layout.panel_rect_px[1]
            || y_px >= layout.panel_rect_px[1] + layout.panel_rect_px[3]
        {
            return None;
        }
        let rel = y_px - layout.first_row_y_px;
        if rel < 0.0 {
            return None;
        }
        let row = (rel / layout.row_height_px).floor() as usize;
        if row < layout.visible_rows {
            Some(row)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, kind_tag: &str, detail: &str) -> CompletionCandidate {
        CompletionCandidate {
            label: label.to_string(),
            filter_text: label.to_string(),
            kind_tag: kind_tag.to_string(),
            kind_group: "function".to_string(),
            detail: detail.to_string(),
            documentation_preview: String::new(),
            insert_text: label.to_string(),
            is_snippet: false,
            text_edit_range: None,
        }
    }

    #[test]
    fn open_filter_navigation_window_and_layout_clamp() {
        let mut popup = CompletionPopupState::new();
        let items: Vec<CompletionCandidate> = (0..12)
            .map(|i| item(&format!("item_{i:02}"), "fn", "fn()"))
            .collect();
        popup.open(7, BufferId(1), 0, (2, 4), items, true, "");
        assert!(popup.visible);
        assert_eq!(popup.visible_indices().len(), 10);
        assert_eq!(popup.selected_index, 0);
        popup.move_up();
        assert_eq!(popup.selected_index, 11);
        assert_eq!(popup.scroll_offset, 2);
        popup.move_down();
        assert_eq!(popup.selected_index, 0);
        assert_eq!(popup.scroll_offset, 0);

        popup.set_query("item_05");
        assert_eq!(popup.filtered_indices.len(), 1);
        assert_eq!(popup.selected_item().unwrap().label, "item_05");
        popup.set_query("zzzz");
        assert!(popup.filtered_indices.is_empty());

        popup.close();
        assert!(!popup.visible);
        assert!(popup.filtered_indices.is_empty());
    }

    #[test]
    fn layout_flips_above_and_clamps_horizontal_bounds() {
        let mut popup = CompletionPopupState::new();
        popup.open(
            1,
            BufferId(1),
            0,
            (0, 0),
            vec![item(
                "very_long_completion_identifier_name",
                "fn",
                "some detail",
            )],
            false,
            "",
        );
        // Caret near bottom of a 300px tall pane -> flips above.
        let pane_editor = [0.0, 0.0, 800.0, 300.0];
        let caret = [790.0, 280.0, 8.0, 18.0];
        let layout = popup.layout(caret, pane_editor, 1.0);
        assert!(layout.panel_rect_px[1] + layout.panel_rect_px[3] <= 280.0);
        assert!(layout.panel_rect_px[0] + layout.panel_rect_px[2] <= 800.0);
        assert!(layout.panel_rect_px[0] >= 0.0);
        assert!(layout.panel_rect_px[2] <= 560.0);
    }
}
