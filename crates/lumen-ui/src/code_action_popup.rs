use lumen_core::BufferId;
use lumen_lsp::CodeActionItem;

use crate::completion_popup::{
    CompletionPopupLayout, MAX_VISIBLE_COMPLETION_ROWS, compute_popup_layout,
};

#[derive(Debug, Clone, Default)]
pub struct CodeActionPopupState {
    pub visible: bool,
    pub generation: u64,
    pub buffer_id: Option<BufferId>,
    pub pane_id: usize,
    pub actions: Vec<CodeActionItem>,
    pub selected_index: Option<usize>,
    pub scroll_offset: usize,
}

impl CodeActionPopupState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn open(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        actions: Vec<CodeActionItem>,
    ) {
        self.visible = !actions.is_empty();
        self.generation = generation;
        self.buffer_id = Some(buffer_id);
        self.pane_id = pane_id;
        self.actions = actions;
        self.selected_index = self.first_enabled_from(0, 1);
        self.scroll_offset = 0;
        self.ensure_selected_visible();
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.generation = 0;
        self.buffer_id = None;
        self.actions.clear();
        self.selected_index = None;
        self.scroll_offset = 0;
    }

    fn first_enabled_from(&self, start: usize, step: isize) -> Option<usize> {
        let len = self.actions.len();
        if len == 0 {
            return None;
        }
        let mut idx = start % len;
        for _ in 0..len {
            if self.actions[idx].disabled_reason.is_none() {
                return Some(idx);
            }
            idx = (idx as isize + step).rem_euclid(len as isize) as usize;
        }
        None
    }

    pub fn move_up(&mut self) {
        let len = self.actions.len();
        if len == 0 {
            return;
        }
        let start = match self.selected_index {
            Some(i) => (i + len - 1) % len,
            None => len - 1,
        };
        if let Some(idx) = self.first_enabled_from(start, -1) {
            self.selected_index = Some(idx);
            self.ensure_selected_visible();
        }
    }

    pub fn move_down(&mut self) {
        let len = self.actions.len();
        if len == 0 {
            return;
        }
        let start = match self.selected_index {
            Some(i) => (i + 1) % len,
            None => 0,
        };
        if let Some(idx) = self.first_enabled_from(start, 1) {
            self.selected_index = Some(idx);
            self.ensure_selected_visible();
        }
    }

    pub fn ensure_selected_visible(&mut self) {
        let Some(selected) = self.selected_index else {
            self.scroll_offset = 0;
            return;
        };
        let rows = MAX_VISIBLE_COMPLETION_ROWS;
        if selected < self.scroll_offset {
            self.scroll_offset = selected;
        } else if selected >= self.scroll_offset + rows {
            self.scroll_offset = selected + 1 - rows;
        }
        let max_start = self
            .actions
            .len()
            .saturating_sub(MAX_VISIBLE_COMPLETION_ROWS);
        self.scroll_offset = self.scroll_offset.min(max_start);
    }

    pub fn scroll_by(&mut self, delta_rows: isize) {
        let max_start = self
            .actions
            .len()
            .saturating_sub(MAX_VISIBLE_COMPLETION_ROWS) as isize;
        self.scroll_offset = (self.scroll_offset as isize + delta_rows).clamp(0, max_start) as usize;
    }

    pub fn visible_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let start = self.scroll_offset.min(self.actions.len());
        let end = (start + MAX_VISIBLE_COMPLETION_ROWS).min(self.actions.len());
        start..end
    }

    pub fn selected_item(&self) -> Option<&CodeActionItem> {
        self.selected_index.and_then(|i| self.actions.get(i))
    }

    pub fn select_visible_row(&mut self, row: usize) -> Option<&CodeActionItem> {
        let idx = self.visible_indices().nth(row)?;
        self.selected_index = Some(idx);
        self.actions.get(idx)
    }

    pub fn layout(
        &self,
        caret_rect_px: [f32; 4],
        pane_editor_rect_px: [f32; 4],
        scale: f32,
    ) -> CompletionPopupLayout {
        let mut max_chars = 24usize;
        for idx in self.visible_indices() {
            if let Some(action) = self.actions.get(idx) {
                max_chars = max_chars.max(
                    4 + action.title.chars().count() + 2 + action.kind_group.chars().count(),
                );
            }
        }
        let rows = self
            .visible_indices()
            .count()
            .clamp(1, MAX_VISIBLE_COMPLETION_ROWS);
        let active_row = self
            .selected_index
            .filter(|i| *i >= self.scroll_offset)
            .map(|i| i - self.scroll_offset);
        compute_popup_layout(
            rows,
            max_chars,
            active_row,
            self.scroll_offset,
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
        (row < layout.visible_rows).then_some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_lsp::{CodeActionItem, ParsedWorkspaceEdit};

    fn action(title: &str, disabled: Option<&str>) -> CodeActionItem {
        CodeActionItem {
            title: title.to_string(),
            kind_tag: "fix".to_string(),
            kind_group: "quickfix".to_string(),
            is_preferred: false,
            disabled_reason: disabled.map(str::to_string),
            edit: Some(ParsedWorkspaceEdit::default()),
            command: None,
            needs_resolve: false,
            raw_json: None,
        }
    }

    #[test]
    fn navigation_skips_disabled_and_scrolls() {
        let mut popup = CodeActionPopupState::new();
        popup.open(
            1,
            BufferId(1),
            0,
            vec![
                action("a", None),
                action("b", Some("not available")),
                action("c", None),
            ],
        );
        assert_eq!(popup.selected_item().unwrap().title, "a");
        popup.move_down();
        assert_eq!(popup.selected_item().unwrap().title, "c");
        popup.move_down();
        assert_eq!(popup.selected_item().unwrap().title, "a");
        popup.move_up();
        assert_eq!(popup.selected_item().unwrap().title, "c");
    }
}
