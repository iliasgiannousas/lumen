use std::path::PathBuf;

use lumen_core::BufferId;

pub const MAX_LISTED_DIRTY_FILES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingConfirmAction {
    Quit,
    CloseTab(BufferId),
    SwitchWorkspace(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmDecision {
    None,
    Save,
    Discard,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmModalState {
    pub action: PendingConfirmAction,
    pub title: String,
    pub dirty_files: Vec<String>,
    pub overflow_count: usize,
}

impl ConfirmModalState {
    pub fn new(action: PendingConfirmAction, title: String, mut all_dirty: Vec<String>) -> Self {
        let overflow_count = all_dirty.len().saturating_sub(MAX_LISTED_DIRTY_FILES);
        all_dirty.truncate(MAX_LISTED_DIRTY_FILES);
        Self {
            action,
            title,
            dirty_files: all_dirty,
            overflow_count,
        }
    }

    pub fn display_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.dirty_files.len() + 1);
        for name in &self.dirty_files {
            lines.push(format!("• {name}"));
        }
        if self.overflow_count > 0 {
            lines.push(format!("+ {} more", self.overflow_count));
        }
        lines
    }

    pub fn hints_text(&self) -> &'static str {
        "[S / Enter] Save   ·   [D] Discard   ·   [Esc] Cancel"
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConfirmModalLayout {
    pub backdrop_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub top_accent_rect_px: [f32; 4],
    pub title_origin_px: [f32; 2],
    pub list_origin_px: [f32; 2],
    pub row_height_px: f32,
    pub hints_origin_px: [f32; 2],
    pub max_text_w_px: f32,
    pub panel_bounds_px: [i32; 4],
}

impl ConfirmModalLayout {
    pub fn compute(
        viewport_w_px: f32,
        viewport_h_px: f32,
        scale_factor: f32,
        item_lines: usize,
    ) -> Self {
        let sf = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let panel_w = (460.0 * sf).min((viewport_w_px - 32.0 * sf).max(200.0));
        let pad_x = 18.0 * sf;
        let pad_top = 16.0 * sf;
        let title_h = 28.0 * sf;
        let row_h = 22.0 * sf;
        let list_gap = 8.0 * sf;
        let hints_gap = 14.0 * sf;
        let hints_h = 22.0 * sf;
        let pad_bottom = 14.0 * sf;
        let accent_h = (2.0 * sf).max(2.0);
        let border_w = 1.0_f32.max(sf.round());

        let rows = item_lines.max(1) as f32;
        let panel_h = accent_h
            + pad_top
            + title_h
            + list_gap
            + rows * row_h
            + hints_gap
            + hints_h
            + pad_bottom;

        let x = ((viewport_w_px - panel_w) * 0.5).max(0.0).round();
        let y = ((viewport_h_px - panel_h) * 0.38).max(16.0 * sf).round();

        let title_y = y + accent_h + pad_top;
        let list_y = title_y + title_h + list_gap;
        let hints_y = list_y + rows * row_h + hints_gap;

        Self {
            backdrop_rect_px: [0.0, 0.0, viewport_w_px, viewport_h_px],
            border_rect_px: [
                x - border_w,
                y - border_w,
                panel_w + border_w * 2.0,
                panel_h + border_w * 2.0,
            ],
            panel_rect_px: [x, y, panel_w, panel_h],
            top_accent_rect_px: [x, y, panel_w, accent_h],
            title_origin_px: [x + pad_x, title_y],
            list_origin_px: [x + pad_x, list_y],
            row_height_px: row_h,
            hints_origin_px: [x + pad_x, hints_y],
            max_text_w_px: (panel_w - pad_x * 2.0).max(80.0),
            panel_bounds_px: [
                x.floor() as i32,
                y.floor() as i32,
                (x + panel_w).ceil() as i32,
                (y + panel_h).ceil() as i32,
            ],
        }
    }
}
