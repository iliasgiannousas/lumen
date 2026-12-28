use std::path::PathBuf;

use lumen_core::diagnostics::{DiagnosticEntry, DiagnosticSeverityFilter, DiagnosticStore};

use crate::editor_view::{
    LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL, TERMINAL_HEADER_HEIGHT_LOGICAL,
};

const PROBLEMS_PAD_X_LOGICAL: f32 = 10.0;
const PROBLEMS_PAD_Y_LOGICAL: f32 = 4.0;
const PROBLEMS_ROW_HEIGHT_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BottomPanelTab {
    #[default]
    Terminal,
    Problems,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemsAction {
    None,
    Redraw,
    SwitchTab(BottomPanelTab),
    JumpToDiagnostic {
        path: PathBuf,
        line: usize,
        col: usize,
    },
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemsHitTarget {
    Tab(BottomPanelTab),
    SeverityFilter(DiagnosticSeverityFilter),
    Row(usize),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProblemsPanelState {
    pub visible: bool,
    pub active_tab: BottomPanelTab,
    pub severity_filter: DiagnosticSeverityFilter,
    pub query: String,
    entries: Vec<DiagnosticEntry>,
    filtered_indices: Vec<usize>,
    selected_index: usize,
    scroll_offset: usize,
    error_count: usize,
    warning_count: usize,
    info_count: usize,
    hint_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProblemsPanelLayout {
    pub panel_rect_px: [f32; 4],
    pub top_border_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub header_border_rect_px: [f32; 4],
    pub terminal_tab_rect_px: [f32; 4],
    pub problems_tab_rect_px: [f32; 4],
    pub active_tab_underline_rect_px: [f32; 4],
    pub filter_rects_px: [(DiagnosticSeverityFilter, [f32; 4]); 4],
    pub list_rect_px: [f32; 4],
    pub list_bounds_px: [i32; 4],
    pub list_first_row_y_px: f32,
    pub row_height_px: f32,
    pub visible_rows: usize,
    pub selected_row_rect_px: Option<[f32; 4]>,
}

impl ProblemsPanelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync_from_store(&mut self, store: &DiagnosticStore) {
        self.entries = store.all_entries();
        let (e, w, i, h) = store.severity_counts();
        self.error_count = e;
        self.warning_count = w;
        self.info_count = i;
        self.hint_count = h;
        self.refilter();
    }

    pub fn error_count(&self) -> usize {
        self.error_count
    }

    pub fn warning_count(&self) -> usize {
        self.warning_count
    }

    pub fn info_count(&self) -> usize {
        self.info_count
    }

    pub fn hint_count(&self) -> usize {
        self.hint_count
    }

    pub fn problems_tab_label(&self) -> String {
        format!("Problems ({}/{})", self.error_count, self.warning_count)
    }

    pub fn set_filter(&mut self, filter: DiagnosticSeverityFilter) {
        if self.severity_filter != filter {
            self.severity_filter = filter;
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.refilter();
        }
    }

    pub fn set_query(&mut self, query: &str) {
        if self.query != query {
            self.query.clear();
            self.query.push_str(query);
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.refilter();
        }
    }

    pub fn refilter(&mut self) {
        self.filtered_indices =
            DiagnosticStore::filter_entries(&self.entries, self.severity_filter, &self.query);
        if self.filtered_indices.is_empty() {
            self.selected_index = 0;
            self.scroll_offset = 0;
        } else {
            self.selected_index = self.selected_index.min(self.filtered_indices.len() - 1);
            self.scroll_offset = self
                .scroll_offset
                .min(self.filtered_indices.len().saturating_sub(1));
        }
    }

    pub fn filtered_len(&self) -> usize {
        self.filtered_indices.len()
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn selected_entry(&self) -> Option<&DiagnosticEntry> {
        let raw_idx = *self.filtered_indices.get(self.selected_index)?;
        self.entries.get(raw_idx)
    }

    pub fn entry_at_filtered(&self, filtered_idx: usize) -> Option<&DiagnosticEntry> {
        let raw_idx = *self.filtered_indices.get(filtered_idx)?;
        self.entries.get(raw_idx)
    }

    pub fn visible_entries(&self, max_rows: usize) -> Vec<(usize, &DiagnosticEntry)> {
        if self.filtered_indices.is_empty() || max_rows == 0 {
            return Vec::new();
        }
        let start = self.scroll_offset.min(self.filtered_indices.len() - 1);
        let end = (start + max_rows).min(self.filtered_indices.len());
        (start..end)
            .filter_map(|fi| {
                self.filtered_indices
                    .get(fi)
                    .and_then(|&raw| self.entries.get(raw))
                    .map(|entry| (fi, entry))
            })
            .collect()
    }

    pub fn move_up(&mut self, max_rows: usize) -> ProblemsAction {
        if self.filtered_indices.is_empty() {
            return ProblemsAction::None;
        }
        if self.selected_index > 0 {
            self.selected_index -= 1;
            self.ensure_selected_visible(max_rows);
            ProblemsAction::Redraw
        } else {
            ProblemsAction::None
        }
    }

    pub fn move_down(&mut self, max_rows: usize) -> ProblemsAction {
        if self.filtered_indices.is_empty() {
            return ProblemsAction::None;
        }
        if self.selected_index + 1 < self.filtered_indices.len() {
            self.selected_index += 1;
            self.ensure_selected_visible(max_rows);
            ProblemsAction::Redraw
        } else {
            ProblemsAction::None
        }
    }

    pub fn scroll_by(&mut self, delta: isize, max_rows: usize) {
        let max_rows = max_rows.max(1);
        let max_start = self.filtered_indices.len().saturating_sub(max_rows) as isize;
        self.scroll_offset = (self.scroll_offset as isize + delta).clamp(0, max_start) as usize;
    }

    fn ensure_selected_visible(&mut self, max_rows: usize) {
        let rows = max_rows.max(1);
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + rows {
            self.scroll_offset = self.selected_index + 1 - rows;
        }
        let max_start = self.filtered_indices.len().saturating_sub(rows);
        self.scroll_offset = self.scroll_offset.min(max_start);
    }

    pub fn activate_selected(&self) -> ProblemsAction {
        let Some(entry) = self.selected_entry() else {
            return ProblemsAction::None;
        };
        ProblemsAction::JumpToDiagnostic {
            path: entry.path.clone(),
            line: entry.item.line,
            col: entry.item.col_start,
        }
    }

    pub fn activate_visible_row(&mut self, visible_row: usize) -> ProblemsAction {
        let target = self.scroll_offset + visible_row;
        if target >= self.filtered_indices.len() {
            return ProblemsAction::None;
        }
        self.selected_index = target;
        self.activate_selected()
    }

    pub fn layout(&self, panel_rect_px: [f32; 4], scale_factor: f32) -> ProblemsPanelLayout {
        let scale = sanitize_scale(scale_factor);
        let [px, py, pw, ph] = panel_rect_px;
        let pw = pw.max(0.0);
        let ph = ph.max(0.0);

        let top_border_h = if ph >= 1.0 { 1.0 } else { ph };
        let top_border_rect_px = [px, py, pw, top_border_h];

        let header_h = (TERMINAL_HEADER_HEIGHT_LOGICAL * scale)
            .round()
            .min((ph - top_border_h).max(0.0));
        let header_y = py + top_border_h;
        let header_rect_px = [px, header_y, pw, header_h];
        let header_border_h = if header_h >= 1.0 { 1.0 } else { 0.0 };
        let header_border_rect_px = [
            px,
            header_y + (header_h - header_border_h).max(0.0),
            pw,
            header_border_h,
        ];

        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
        let pad_x = (PROBLEMS_PAD_X_LOGICAL * scale).round();

        // Tab buttons on the left: "Terminal" and "Problems (E/W)"
        let term_w = ((8.0 * cell_w) + 2.0 * pad_x).min(pw * 0.35).round();
        let prob_label_chars = self.problems_tab_label().chars().count().max(12) as f32;
        let prob_w = ((prob_label_chars * cell_w) + 2.0 * pad_x)
            .min((pw - term_w).max(0.0))
            .round();
        let terminal_tab_rect_px = [px, header_y, term_w, header_h];
        let problems_tab_rect_px = [px + term_w, header_y, prob_w, header_h];

        let active_tab_rect = match self.active_tab {
            BottomPanelTab::Terminal => terminal_tab_rect_px,
            BottomPanelTab::Problems => problems_tab_rect_px,
        };
        let underline_h = (2.0 * scale).round().max(1.0).min(header_h);
        let active_tab_underline_rect_px = [
            active_tab_rect[0],
            header_y + (header_h - underline_h).max(0.0),
            active_tab_rect[2],
            underline_h,
        ];

        // Severity filter chips placed right-aligned within remaining header space.
        let filter_kinds = [
            (DiagnosticSeverityFilter::All, 3.0),
            (DiagnosticSeverityFilter::Errors, 3.0),
            (DiagnosticSeverityFilter::Warnings, 4.0),
            (DiagnosticSeverityFilter::InfoAndHints, 4.0),
        ];
        let chip_gap = (4.0 * scale).round();
        let chip_pad = (6.0 * scale).round();
        let chips_right = px + pw - pad_x;
        let tabs_right = problems_tab_rect_px[0] + problems_tab_rect_px[2] + chip_gap;
        let avail_chips_w = (chips_right - tabs_right).max(0.0);

        let mut desired_ws = [0.0f32; 4];
        let mut total_desired = 0.0f32;
        for (idx, &(_, chars)) in filter_kinds.iter().enumerate() {
            let w = (chars * cell_w + 2.0 * chip_pad).round();
            desired_ws[idx] = w;
            total_desired += w;
        }
        let total_with_gaps = total_desired + chip_gap * 3.0;

        let mut filter_rects_px = [
            (DiagnosticSeverityFilter::All, [0.0; 4]),
            (DiagnosticSeverityFilter::Errors, [0.0; 4]),
            (DiagnosticSeverityFilter::Warnings, [0.0; 4]),
            (DiagnosticSeverityFilter::InfoAndHints, [0.0; 4]),
        ];
        if avail_chips_w >= 40.0 * scale {
            let scale_down = if total_with_gaps > avail_chips_w {
                (avail_chips_w - chip_gap * 3.0).max(0.0) / total_desired.max(1.0)
            } else {
                1.0
            };
            let chip_h = (header_h - 4.0 * scale).max(1.0);
            let chip_y = header_y + ((header_h - chip_h) * 0.5).max(0.0);
            let mut cursor_right = chips_right;
            for idx in (0..4).rev() {
                let w = (desired_ws[idx] * scale_down).floor().max(0.0);
                let x = (cursor_right - w).max(tabs_right);
                filter_rects_px[idx] = (filter_kinds[idx].0, [x, chip_y, w, chip_h]);
                cursor_right = x - chip_gap;
            }
        }

        let list_y = header_y + header_h;
        let list_h = (py + ph - list_y).max(0.0);
        let list_rect_px = [px, list_y, pw, list_h];
        let list_bounds_px = [
            px.round() as i32,
            list_y.round() as i32,
            (px + pw).round() as i32,
            (list_y + list_h).round() as i32,
        ];

        let pad_y = (PROBLEMS_PAD_Y_LOGICAL * scale).round();
        let row_height_px = (PROBLEMS_ROW_HEIGHT_LOGICAL * scale).max(1.0);
        let usable_list_h = (list_h - pad_y).max(0.0);
        let visible_rows = (usable_list_h / row_height_px).floor() as usize;

        let selected_row_rect_px = if self.filtered_indices.is_empty() || visible_rows == 0 {
            None
        } else if self.selected_index >= self.scroll_offset
            && self.selected_index < self.scroll_offset + visible_rows
        {
            let rel = self.selected_index - self.scroll_offset;
            let row_y = list_y + pad_y + rel as f32 * row_height_px;
            Some([px, row_y, pw, row_height_px])
        } else {
            None
        };

        ProblemsPanelLayout {
            panel_rect_px: [px, py, pw, ph],
            top_border_rect_px,
            header_rect_px,
            header_border_rect_px,
            terminal_tab_rect_px,
            problems_tab_rect_px,
            active_tab_underline_rect_px,
            filter_rects_px,
            list_rect_px,
            list_bounds_px,
            list_first_row_y_px: list_y + pad_y,
            row_height_px,
            visible_rows,
            selected_row_rect_px,
        }
    }

    pub fn hit_test(
        &self,
        layout: &ProblemsPanelLayout,
        x_px: f32,
        y_px: f32,
    ) -> Option<ProblemsHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if rect_contains(layout.terminal_tab_rect_px, x_px, y_px) {
            return Some(ProblemsHitTarget::Tab(BottomPanelTab::Terminal));
        }
        if rect_contains(layout.problems_tab_rect_px, x_px, y_px) {
            return Some(ProblemsHitTarget::Tab(BottomPanelTab::Problems));
        }
        for &(kind, rect) in &layout.filter_rects_px {
            if rect_contains(rect, x_px, y_px) {
                return Some(ProblemsHitTarget::SeverityFilter(kind));
            }
        }
        if rect_contains(layout.list_rect_px, x_px, y_px) && layout.visible_rows > 0 {
            let rel_y = y_px - layout.list_first_row_y_px;
            if rel_y >= 0.0 {
                let vis_row = (rel_y / layout.row_height_px).floor() as usize;
                if vis_row < layout.visible_rows
                    && self.scroll_offset + vis_row < self.filtered_indices.len()
                {
                    return Some(ProblemsHitTarget::Row(vis_row));
                }
            }
        }
        None
    }
}

fn rect_contains(rect: [f32; 4], x_px: f32, y_px: f32) -> bool {
    let [rx, ry, rw, rh] = rect;
    rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.1, 16.0)
    } else {
        1.0
    }
}
