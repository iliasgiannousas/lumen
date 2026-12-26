use lumen_core::BufferId;
use lumen_lsp::RangeDto;

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

const RENAME_W_LOGICAL: f32 = 260.0;
const RENAME_MIN_W_LOGICAL: f32 = 160.0;
const RENAME_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 12.0;
const RENAME_ERROR_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 2.0;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenamePopupState {
    pub visible: bool,
    pub buffer_id: Option<BufferId>,
    pub pane_id: usize,
    pub target_line: usize,
    pub target_utf16_col: u32,
    pub replace_range: Option<RangeDto>,
    pub input: String,
    pub selection_all: bool,
    pub cursor_char: usize,
    pub generation: u64,
    pub pending_prepare: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenamePopupLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub selection_rect_px: Option<[f32; 4]>,
    pub caret_rect_px: Option<[f32; 4]>,
    pub text_origin_px: [f32; 2],
    pub text_bounds_px: [i32; 4],
    pub error_origin_px: [f32; 2],
    pub error_bounds_px: [i32; 4],
    pub error_rect_px: Option<[f32; 4]>,
}

impl RenamePopupState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        buffer_id: BufferId,
        pane_id: usize,
        target_line: usize,
        target_utf16_col: u32,
        replace_range: Option<RangeDto>,
        initial_text: String,
        generation: u64,
        pending_prepare: bool,
    ) {
        self.visible = true;
        self.buffer_id = Some(buffer_id);
        self.pane_id = pane_id;
        self.target_line = target_line;
        self.target_utf16_col = target_utf16_col;
        self.replace_range = replace_range;
        self.cursor_char = initial_text.chars().count();
        self.input = initial_text;
        self.selection_all = true;
        self.generation = generation;
        self.pending_prepare = pending_prepare;
        self.error = None;
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.buffer_id = None;
        self.replace_range = None;
        self.input.clear();
        self.selection_all = false;
        self.cursor_char = 0;
        self.pending_prepare = false;
        self.error = None;
    }

    pub fn clear_selection_for_edit(&mut self) -> bool {
        if self.selection_all {
            self.selection_all = false;
            self.input.clear();
            self.cursor_char = 0;
            true
        } else {
            false
        }
    }

    pub fn insert_str(&mut self, text: &str) {
        let clean: String = text
            .chars()
            .filter(|c| *c >= ' ' && *c != '\x7f' && *c != '\n' && *c != '\r')
            .collect();
        if clean.is_empty() {
            return;
        }
        self.clear_selection_for_edit();
        let byte = self
            .input
            .char_indices()
            .nth(self.cursor_char)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len());
        self.input.insert_str(byte, &clean);
        self.cursor_char += clean.chars().count();
    }

    pub fn backspace(&mut self) {
        if self.clear_selection_for_edit() {
            return;
        }
        if self.cursor_char == 0 {
            return;
        }
        let start = self
            .input
            .char_indices()
            .nth(self.cursor_char - 1)
            .map(|(i, _)| i)
            .unwrap_or(0);
        let end = self
            .input
            .char_indices()
            .nth(self.cursor_char)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len());
        self.input.replace_range(start..end, "");
        self.cursor_char -= 1;
    }

    pub fn delete(&mut self) {
        if self.clear_selection_for_edit() {
            return;
        }
        let len = self.input.chars().count();
        if self.cursor_char >= len {
            return;
        }
        let start = self
            .input
            .char_indices()
            .nth(self.cursor_char)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len());
        let end = self
            .input
            .char_indices()
            .nth(self.cursor_char + 1)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len());
        self.input.replace_range(start..end, "");
    }

    pub fn move_left(&mut self) {
        if self.selection_all {
            self.selection_all = false;
            self.cursor_char = 0;
            return;
        }
        self.cursor_char = self.cursor_char.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        if self.selection_all {
            self.selection_all = false;
            self.cursor_char = self.input.chars().count();
            return;
        }
        self.cursor_char = (self.cursor_char + 1).min(self.input.chars().count());
    }

    pub fn select_all(&mut self) {
        self.selection_all = true;
        self.cursor_char = self.input.chars().count();
    }

    pub fn copy_text(&self) -> Option<String> {
        if self.selection_all && !self.input.is_empty() {
            Some(self.input.clone())
        } else {
            None
        }
    }

    pub fn cut_text(&mut self) -> Option<String> {
        let text = self.copy_text()?;
        self.input.clear();
        self.cursor_char = 0;
        self.selection_all = false;
        Some(text)
    }

    pub fn paste_text(&mut self, text: &str) {
        self.insert_str(text);
    }

    pub fn set_error(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
    }

    pub fn layout(
        &self,
        anchor_rect_px: [f32; 4],
        pane_editor_rect_px: [f32; 4],
        scale: f32,
    ) -> RenamePopupLayout {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let pane_left = pane_editor_rect_px[0];
        let pane_top = pane_editor_rect_px[1];
        let pane_right = pane_editor_rect_px[0] + pane_editor_rect_px[2];
        let pane_bottom = pane_editor_rect_px[1] + pane_editor_rect_px[3];
        let max_w = (pane_editor_rect_px[2] - 8.0 * scale).max(RENAME_MIN_W_LOGICAL * scale);
        let w_px = (RENAME_W_LOGICAL * scale).min(max_w).round().max(1.0);
        let h_px = (RENAME_H_LOGICAL * scale).round().max(1.0);
        let margin = 4.0 * scale;
        let x = anchor_rect_px[0]
            .min(pane_right - w_px - margin)
            .max(pane_left + margin)
            .round();
        let below_y = anchor_rect_px[1] + anchor_rect_px[3] + 4.0 * scale;
        let above_y = anchor_rect_px[1] - h_px - 4.0 * scale;
        let y = if below_y + h_px <= pane_bottom - margin {
            below_y
        } else if above_y >= pane_top + margin {
            above_y
        } else {
            below_y
                .min(pane_bottom - h_px - margin)
                .max(pane_top + margin)
        }
        .round();
        let panel_rect_px = [x, y, w_px, h_px];
        let border_rect_px = panel_rect_px;
        let pad_x = 8.0 * scale;
        let text_logical_w = ((w_px - pad_x * 2.0) / scale).max(1.0);
        let text_origin_px = [
            x + pad_x,
            y + ((h_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
        ];
        let text_bounds_px = [
            (x + pad_x).round() as i32,
            y.round() as i32,
            (x + w_px - pad_x).round() as i32,
            (y + h_px).round() as i32,
        ];
        let selection_rect_px = if self.selection_all && !self.input.is_empty() {
            let sel_w = (self.input.chars().count() as f32 * MONO_CELL_WIDTH_LOGICAL * scale)
                .min(text_logical_w * scale);
            Some([
                text_origin_px[0],
                text_origin_px[1],
                sel_w,
                LINE_HEIGHT_LOGICAL * scale,
            ])
        } else {
            None
        };
        let caret_rect_px = if !self.selection_all {
            let caret_w = (2.0 * scale).max(1.0);
            let max_offset = (text_logical_w * scale - caret_w).max(0.0);
            let offset_x =
                (self.cursor_char as f32 * MONO_CELL_WIDTH_LOGICAL * scale).clamp(0.0, max_offset);
            Some([
                text_origin_px[0] + offset_x,
                text_origin_px[1],
                caret_w,
                LINE_HEIGHT_LOGICAL * scale,
            ])
        } else {
            None
        };
        let (error_rect_px, error_origin_px, error_bounds_px) = if self.error.is_some() {
            let eh = (RENAME_ERROR_H_LOGICAL * scale).round();
            let ey = (y + h_px + 2.0 * scale).min(pane_bottom - eh).max(y + h_px);
            (
                Some([x, ey, w_px, eh]),
                [x + pad_x, ey],
                [
                    (x + pad_x).round() as i32,
                    ey.round() as i32,
                    (x + w_px - pad_x).round() as i32,
                    (ey + eh).round() as i32,
                ],
            )
        } else {
            (None, [0.0, 0.0], [0, 0, 0, 0])
        };
        RenamePopupLayout {
            border_rect_px,
            panel_rect_px,
            selection_rect_px,
            caret_rect_px,
            text_origin_px,
            text_bounds_px,
            error_origin_px,
            error_bounds_px,
            error_rect_px,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_editing_selection_and_snippet_of_keys() {
        let mut s = RenamePopupState::new();
        s.open(BufferId(1), 0, 2, 4, None, "oldName".to_string(), 5, false);
        assert!(s.selection_all);
        s.insert_str("new");
        assert_eq!(s.input, "new");
        s.insert_str("Name");
        assert_eq!(s.input, "newName");
        s.backspace();
        assert_eq!(s.input, "newNam");
        s.move_left();
        s.delete();
        assert_eq!(s.input, "newNa");
        s.select_all();
        assert_eq!(s.cut_text().as_deref(), Some("newNa"));
        assert_eq!(s.input, "");
        s.paste_text("x");
        assert_eq!(s.input, "x");
        s.close();
        assert!(!s.visible);
    }

    #[test]
    fn layout_clamps_inside_pane() {
        let mut s = RenamePopupState::new();
        s.open(BufferId(1), 0, 0, 0, None, "x".to_string(), 1, false);
        s.set_error("rejected");
        let pane = [0.0, 0.0, 400.0, 300.0];
        let layout = s.layout([390.0, 280.0, 8.0, 18.0], pane, 1.0);
        assert!(layout.border_rect_px[0] + layout.border_rect_px[2] <= 400.0);
        assert!(layout.error_rect_px.is_some());
    }
}
