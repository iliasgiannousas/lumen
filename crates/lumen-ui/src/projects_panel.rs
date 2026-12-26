use std::path::Path;

use lumen_core::{SavedProject, canonicalize_workspace_path};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics};
use crate::sidebar::{SIDEBAR_PAD_X_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL};

const PROJECTS_PAD_X_LOGICAL: f32 = 8.0;
const PROJECTS_PAD_Y_LOGICAL: f32 = 8.0;
const PROJECTS_BUTTON_HEIGHT_LOGICAL: f32 = 26.0;
const PROJECTS_ROW_GAP_LOGICAL: f32 = 6.0;
const PROJECTS_STATUS_HEIGHT_LOGICAL: f32 = 18.0;
const PROJECTS_LIST_TOP_GAP_LOGICAL: f32 = 4.0;
const PROJECTS_DELETE_BTN_W_LOGICAL: f32 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectsHitTarget {
    SaveButton,
    ProjectRow(usize),
    DeleteRow(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectsPanelState {
    selected_index: usize,
    scroll_offset: usize,
}

impl ProjectsPanelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn select(&mut self, index: usize, row_count: usize) {
        if row_count == 0 {
            self.selected_index = 0;
        } else {
            self.selected_index = index.min(row_count - 1);
        }
    }

    pub fn move_up(&mut self, row_count: usize) -> bool {
        if row_count == 0 || self.selected_index == 0 {
            return false;
        }
        self.selected_index = self.selected_index.min(row_count - 1).saturating_sub(1);
        true
    }

    pub fn move_down(&mut self, row_count: usize) -> bool {
        if row_count == 0 || self.selected_index + 1 >= row_count {
            return false;
        }
        self.selected_index += 1;
        true
    }

    pub fn clamp_to_len(&mut self, row_count: usize, visible_rows: usize) {
        if row_count == 0 {
            self.selected_index = 0;
            self.scroll_offset = 0;
            return;
        }
        if self.selected_index >= row_count {
            self.selected_index = row_count - 1;
        }
        let max_scroll = row_count.saturating_sub(visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    pub fn ensure_selected_visible(&mut self, row_count: usize, visible_rows: usize) {
        if row_count == 0 || visible_rows == 0 {
            self.scroll_offset = 0;
            return;
        }
        self.clamp_to_len(row_count, visible_rows);
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + visible_rows {
            self.scroll_offset = self.selected_index + 1 - visible_rows;
        }
    }

    pub fn scroll_by(&mut self, delta_lines: isize, row_count: usize, visible_rows: usize) -> bool {
        if row_count == 0 || visible_rows == 0 {
            return false;
        }
        let max_scroll = row_count.saturating_sub(visible_rows);
        let before = self.scroll_offset.min(max_scroll);
        let next = if delta_lines < 0 {
            before.saturating_sub(delta_lines.unsigned_abs())
        } else {
            before.saturating_add(delta_lines as usize).min(max_scroll)
        };
        self.scroll_offset = next;
        next != before
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRowView {
    pub index: usize,
    pub name: String,
    pub display_text: String,
    pub is_active: bool,
    pub is_selected: bool,
    pub exists: bool,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub delete_rect_px: [f32; 4],
    pub delete_text_origin_px: [f32; 2],
    pub text_bounds_px: [i32; 4],
    pub accent_bar_rect_px: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsPanelLayout {
    pub save_button_border_rect_px: [f32; 4],
    pub save_button_rect_px: [f32; 4],
    pub save_button_text_origin_px: [f32; 2],
    pub save_button_bounds_px: [i32; 4],
    pub status_text: String,
    pub status_origin_px: [f32; 2],
    pub status_bounds_px: [i32; 4],
    pub list_bounds_px: [i32; 4],
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub rows: Vec<ProjectRowView>,
}

impl ProjectsPanelLayout {
    pub fn max_visible_rows_below_y(metrics: &LayoutMetrics, content_top_y_px: f32) -> usize {
        if !content_top_y_px.is_finite() {
            return 0;
        }
        let scale = sanitize_scale(metrics.scale_factor);
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let header_h_px = (PROJECTS_PAD_Y_LOGICAL
            + PROJECTS_BUTTON_HEIGHT_LOGICAL
            + PROJECTS_ROW_GAP_LOGICAL
            + PROJECTS_STATUS_HEIGHT_LOGICAL
            + PROJECTS_LIST_TOP_GAP_LOGICAL)
            * scale;
        let list_top_y = (top_y_px + header_h_px).min(metrics.editor_bottom_y_px);
        let avail_h_logical = ((metrics.editor_bottom_y_px - list_top_y).max(0.0)) / scale;
        (avail_h_logical / SIDEBAR_ROW_HEIGHT_LOGICAL)
            .floor()
            .max(0.0) as usize
    }

    pub fn compute_below_y(
        projects: &[SavedProject],
        panel: &ProjectsPanelState,
        metrics: &LayoutMetrics,
        current_workspace: &Path,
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
        let pad_x = (PROJECTS_PAD_X_LOGICAL * scale).round();
        let pad_y = (PROJECTS_PAD_Y_LOGICAL * scale).round();
        let btn_h = (PROJECTS_BUTTON_HEIGHT_LOGICAL * scale).round().max(1.0);
        let row_gap = (PROJECTS_ROW_GAP_LOGICAL * scale).round();
        let status_h = (PROJECTS_STATUS_HEIGHT_LOGICAL * scale).round();
        let list_gap = (PROJECTS_LIST_TOP_GAP_LOGICAL * scale).round();

        let inner_w = (bar_w - pad_x * 2.0).max(1.0);
        let save_button_border_rect_px = [bar_x + pad_x, top_y_px + pad_y, inner_w, btn_h];
        let inset = 1.0_f32.max(scale.round().min(2.0));
        let save_button_rect_px = [
            save_button_border_rect_px[0] + inset,
            save_button_border_rect_px[1] + inset,
            (save_button_border_rect_px[2] - inset * 2.0).max(1.0),
            (save_button_border_rect_px[3] - inset * 2.0).max(1.0),
        ];
        let text_v_pad_btn = ((btn_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let save_button_text_origin_px = [
            save_button_rect_px[0] + (8.0 * scale).round(),
            save_button_border_rect_px[1] + text_v_pad_btn,
        ];
        let save_button_bounds_px = rect_to_bounds(save_button_border_rect_px);

        let status_y = save_button_border_rect_px[1] + btn_h + row_gap;
        let status_origin_px = [bar_x + pad_x, status_y];
        let status_bounds_px = rect_to_bounds([bar_x + pad_x, status_y, inner_w, status_h]);
        let status_text = if projects.is_empty() {
            "No saved projects".to_string()
        } else if projects.len() == 1 {
            "1 saved project".to_string()
        } else {
            format!("{} saved projects", projects.len())
        };

        let list_top_y = (status_y + status_h + list_gap).min(metrics.editor_bottom_y_px);
        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let max_visible_rows = Self::max_visible_rows_below_y(metrics, top_y_px);
        let (scroll_offset, end_idx) = if max_visible_rows == 0 || projects.is_empty() {
            (0, 0)
        } else {
            let max_scroll = projects.len().saturating_sub(max_visible_rows);
            let start = panel.scroll_offset.min(max_scroll);
            let end = (start + max_visible_rows).min(projects.len());
            (start, end)
        };

        let current_canon = canonicalize_workspace_path(current_workspace);
        let row_pad_x = (SIDEBAR_PAD_X_LOGICAL * scale).round();
        let delete_btn_w = (PROJECTS_DELETE_BTN_W_LOGICAL * scale).round().max(14.0);
        let accent_bar_w = (2.0 * scale).round().max(2.0).min(bar_w);
        let text_v_pad_row = ((row_height_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);

        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        for (vis_idx, proj) in projects[scroll_offset..end_idx].iter().enumerate() {
            let index = scroll_offset + vis_idx;
            let is_active = proj.path == current_canon;
            let is_selected = index == panel.selected_index;
            let exists = proj.path.is_dir();
            let prefix = if is_active { "● " } else { "  " };
            let display_text = if exists {
                format!("{prefix}{}", proj.name)
            } else {
                format!("{prefix}{} (missing)", proj.name)
            };

            let row_y = list_top_y + vis_idx as f32 * row_height_px;
            let rect_px = [bar_x, row_y, bar_w, row_height_px];
            let delete_rect_px = [
                (bar_x + bar_w - delete_btn_w - (4.0 * scale).round()).max(bar_x),
                row_y,
                delete_btn_w,
                row_height_px,
            ];
            let delete_text_origin_px = [
                delete_rect_px[0] + (6.0 * scale).round(),
                row_y + text_v_pad_row,
            ];
            let accent_bar_rect_px = if is_selected && focused || is_active {
                Some([bar_x, row_y, accent_bar_w, row_height_px])
            } else {
                None
            };

            let text_right_px = (delete_rect_px[0] - (4.0 * scale).round())
                .max(bar_x)
                .round() as i32;
            let text_bounds_px = [
                bar_x.round() as i32,
                row_y.round() as i32,
                text_right_px,
                (row_y + row_height_px).round() as i32,
            ];

            rows.push(ProjectRowView {
                index,
                name: proj.name.clone(),
                display_text,
                is_active,
                is_selected,
                exists,
                rect_px,
                text_origin_px: [bar_x + row_pad_x, row_y + text_v_pad_row],
                delete_rect_px,
                delete_text_origin_px,
                text_bounds_px,
                accent_bar_rect_px,
            });
        }

        let list_bounds_px = [
            bar_x.round() as i32,
            list_top_y.round() as i32,
            (bar_x + bar_w).round() as i32,
            (metrics.editor_bottom_y_px.round() as i32).max(list_top_y.round() as i32),
        ];

        Some(Self {
            save_button_border_rect_px,
            save_button_rect_px,
            save_button_text_origin_px,
            save_button_bounds_px,
            status_text,
            status_origin_px,
            status_bounds_px,
            list_bounds_px,
            row_height_px,
            max_visible_rows,
            scroll_offset,
            rows,
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<ProjectsHitTarget> {
        if rect_contains(self.save_button_border_rect_px, x_px, y_px) {
            return Some(ProjectsHitTarget::SaveButton);
        }
        for row in &self.rows {
            if rect_contains(row.delete_rect_px, x_px, y_px) {
                return Some(ProjectsHitTarget::DeleteRow(row.index));
            }
            if rect_contains(row.rect_px, x_px, y_px) {
                return Some(ProjectsHitTarget::ProjectRow(row.index));
            }
        }
        None
    }
}

fn rect_contains(rect: [f32; 4], x: f32, y: f32) -> bool {
    x >= rect[0] && x < rect[0] + rect[2] && y >= rect[1] && y < rect[1] + rect[3]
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn state_navigation_and_scroll() {
        let mut s = ProjectsPanelState::new();
        assert!(!s.move_up(0));
        assert!(!s.move_down(0));
        assert!(s.move_down(3));
        assert_eq!(s.selected_index(), 1);
        assert!(s.move_down(3));
        assert_eq!(s.selected_index(), 2);
        assert!(!s.move_down(3));
        s.ensure_selected_visible(3, 2);
        assert_eq!(s.scroll_offset(), 1);
        assert!(s.move_up(3));
        assert_eq!(s.selected_index(), 1);
        s.clamp_to_len(1, 2);
        assert_eq!(s.selected_index(), 0);
        assert_eq!(s.scroll_offset(), 0);
    }

    #[test]
    fn layout_hit_tests_button_row_and_delete() {
        let mut view = crate::editor_view::EditorView::new(1280, 720, 1.0);
        view.set_sidebar(true, 240.0);
        let metrics = view.metrics(100);
        let project_path = canonicalize_workspace_path(&std::env::temp_dir());
        let projects = vec![SavedProject {
            name: "Alpha".to_string(),
            path: project_path.clone(),
        }];
        let panel = ProjectsPanelState::new();
        let layout = ProjectsPanelLayout::compute_below_y(
            &projects,
            &panel,
            &metrics,
            &project_path,
            metrics.editor_top_y_px + 24.0,
            true,
        )
        .unwrap();

        let btn = layout.save_button_border_rect_px;
        assert_eq!(
            layout.hit_test(btn[0] + 4.0, btn[1] + 4.0),
            Some(ProjectsHitTarget::SaveButton)
        );
        let row = &layout.rows[0];
        assert!(row.is_active);
        assert_eq!(
            layout.hit_test(row.rect_px[0] + 8.0, row.rect_px[1] + 4.0),
            Some(ProjectsHitTarget::ProjectRow(0))
        );
        assert_eq!(
            layout.hit_test(row.delete_rect_px[0] + 4.0, row.delete_rect_px[1] + 4.0),
            Some(ProjectsHitTarget::DeleteRow(0))
        );
    }

    #[test]
    fn switcher_has_three_non_overlapping_tabs_at_default_width() {
        use crate::project_search_ui::{SidebarMode, SidebarModeSwitcherLayout};
        let mut view = crate::editor_view::EditorView::new(1280, 720, 1.0);
        view.set_sidebar(true, 240.0);
        let metrics = view.metrics(100);
        let sw = SidebarModeSwitcherLayout::compute(&metrics, SidebarMode::Projects).unwrap();

        // All 3 tabs fit inside 240px and hit-test cleanly.
        assert_eq!(
            sw.hit_test(sw.files_tab_rect_px[0] + 2.0, sw.files_tab_rect_px[1] + 4.0),
            Some(SidebarMode::Files)
        );
        assert_eq!(
            sw.hit_test(
                sw.search_tab_rect_px[0] + 2.0,
                sw.search_tab_rect_px[1] + 4.0
            ),
            Some(SidebarMode::Search)
        );
        assert_eq!(
            sw.hit_test(
                sw.projects_tab_rect_px[0] + 2.0,
                sw.projects_tab_rect_px[1] + 4.0
            ),
            Some(SidebarMode::Projects)
        );
        assert_eq!(sw.active_underline_rect_px[0], sw.projects_tab_rect_px[0]);
        assert_eq!(sw.active_underline_rect_px[2], sw.projects_tab_rect_px[2]);
        assert!(sw.projects_tab_rect_px[2] >= 67.0); // Fits "Projects" (8 * 8.4 = 67.2) with room.
        assert_eq!(
            sw.projects_tab_rect_px[0] + sw.projects_tab_rect_px[2],
            sw.bar_rect_px[0] + sw.bar_rect_px[2]
        );
    }

    #[test]
    fn save_project_path_input_validates_non_empty_name() {
        use crate::path_input::{PathInputMode, PathInputState};
        let mut input = PathInputState::new(
            PathInputMode::SaveProject {
                workspace_root: PathBuf::from("/tmp"),
            },
            "   ".to_string(),
            PathBuf::from("/tmp"),
        );
        assert!(input.validate().is_none());
        assert!(input.error.is_some());

        input.insert_text("My Project");
        let res = input.validate().unwrap();
        assert_eq!(res, PathBuf::from("My Project"));
        assert!(input.error.is_none());
        assert_eq!(input.prompt_label(), "Save Current Project As");
    }
}
