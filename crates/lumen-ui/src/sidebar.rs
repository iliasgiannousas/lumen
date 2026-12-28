use std::path::Path;

use lumen_core::{FileTree, normalize_path};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics};

pub const SIDEBAR_DEFAULT_WIDTH_LOGICAL: f32 = 240.0;
pub const SIDEBAR_MIN_WIDTH_LOGICAL: f32 = 192.0;
pub const SIDEBAR_MAX_WIDTH_LOGICAL: f32 = 480.0;
pub const SIDEBAR_HEADER_HEIGHT_LOGICAL: f32 = 24.0;
pub const SIDEBAR_ROW_HEIGHT_LOGICAL: f32 = 22.0;
pub const SIDEBAR_PAD_X_LOGICAL: f32 = 10.0;
pub const SIDEBAR_INDENT_LOGICAL: f32 = 14.0;
pub const SIDEBAR_RESIZE_HANDLE_LOGICAL: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRowRole {
    Directory,
    ActiveFile,
    File,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarRowView {
    pub index: usize,
    pub depth: usize,
    pub prefix: &'static str,
    pub name: String,
    pub display_text: String,
    pub role: SidebarRowRole,
    pub is_selected: bool,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub accent_bar_rect_px: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarLayout {
    pub panel_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub bounds_px: [i32; 4],
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub selected_bg_rect_px: Option<[f32; 4]>,
    pub selected_accent_rect_px: Option<[f32; 4]>,
    pub rows: Vec<SidebarRowView>,
}

impl SidebarLayout {
    pub fn max_visible_rows(metrics: &LayoutMetrics) -> usize {
        Self::max_visible_rows_below_y(metrics, metrics.editor_top_y_px)
    }

    pub fn max_visible_rows_below_y(metrics: &LayoutMetrics, content_top_y_px: f32) -> usize {
        if !content_top_y_px.is_finite() {
            return 0;
        }
        let scale = sanitize_scale(metrics.scale_factor);
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let editor_h_px = (metrics.editor_bottom_y_px - top_y_px).max(0.0);
        let editor_h_logical = editor_h_px / scale;
        (editor_h_logical / SIDEBAR_ROW_HEIGHT_LOGICAL)
            .floor()
            .max(0.0) as usize
    }

    pub fn compute(
        tree: &FileTree,
        metrics: &LayoutMetrics,
        active_file: Option<&Path>,
    ) -> Option<Self> {
        Self::compute_below_y(tree, metrics, active_file, metrics.editor_top_y_px)
    }

    pub fn compute_below_y(
        tree: &FileTree,
        metrics: &LayoutMetrics,
        active_file: Option<&Path>,
        content_top_y_px: f32,
    ) -> Option<Self> {
        if !metrics.sidebar_visible
            || metrics.sidebar_w_px <= 0.0
            || metrics.sidebar_rect_px[3] <= 0.0
            || !content_top_y_px.is_finite()
        {
            return None;
        }

        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let scale = sanitize_scale(metrics.scale_factor);
        let max_visible_rows = Self::max_visible_rows_below_y(metrics, top_y_px);
        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let pad_x_px = (SIDEBAR_PAD_X_LOGICAL * scale).round();
        let indent_px = SIDEBAR_INDENT_LOGICAL * scale;
        let accent_bar_w_px = (2.0 * scale).round().max(2.0).min(metrics.sidebar_w_px);
        let text_v_pad_px = ((row_height_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);

        let all_rows = tree.rows();
        let (scroll_offset, end_idx) = if max_visible_rows == 0 || all_rows.is_empty() {
            (0, 0)
        } else {
            let max_scroll = all_rows.len().saturating_sub(max_visible_rows);
            let start = tree.scroll_offset().min(max_scroll);
            let end = (start + max_visible_rows).min(all_rows.len());
            (start, end)
        };

        let active_norm = active_file.map(normalize_path);
        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        let mut selected_bg_rect_px = None;
        let mut selected_accent_rect_px = None;

        for (vis_idx, row) in all_rows[scroll_offset..end_idx].iter().enumerate() {
            let index = scroll_offset + vis_idx;
            let prefix = if row.is_dir {
                if row.is_expanded { "▾ " } else { "▸ " }
            } else {
                "  "
            };
            let role = if row.is_dir {
                SidebarRowRole::Directory
            } else if active_norm
                .as_ref()
                .is_some_and(|active| *active == normalize_path(&row.path))
            {
                SidebarRowRole::ActiveFile
            } else {
                SidebarRowRole::File
            };

            let is_selected = index == tree.selected_index();
            let row_y_px = top_y_px + vis_idx as f32 * row_height_px;
            let rect_px = [0.0, row_y_px, metrics.sidebar_w_px, row_height_px];
            let text_x_px = pad_x_px + row.depth as f32 * indent_px;
            let text_y_px = row_y_px + text_v_pad_px;
            let accent_bar_rect_px = if is_selected {
                let bar = [0.0, row_y_px, accent_bar_w_px, row_height_px];
                selected_bg_rect_px = Some(rect_px);
                selected_accent_rect_px = Some(bar);
                Some(bar)
            } else {
                None
            };

            rows.push(SidebarRowView {
                index,
                depth: row.depth,
                prefix,
                name: row.name.clone(),
                display_text: format!("{prefix}{}", row.name),
                role,
                is_selected,
                rect_px,
                text_origin_px: [text_x_px, text_y_px],
                accent_bar_rect_px,
            });
        }

        let left = metrics.sidebar_rect_px[0].round() as i32;
        let top = top_y_px.round() as i32;
        let right = ((metrics.sidebar_rect_px[0] + metrics.sidebar_rect_px[2] - pad_x_px).round()
            as i32)
            .max(left);
        let bottom = (metrics.editor_bottom_y_px.round() as i32).max(top);

        Some(Self {
            panel_rect_px: metrics.sidebar_rect_px,
            border_rect_px: metrics.sidebar_border_rect_px,
            bounds_px: [left, top, right, bottom],
            row_height_px,
            max_visible_rows,
            scroll_offset,
            selected_bg_rect_px,
            selected_accent_rect_px,
            rows,
        })
    }

    pub fn row_at_y(
        metrics: &LayoutMetrics,
        scroll_offset: usize,
        row_count: usize,
        y_px: f32,
    ) -> Option<usize> {
        Self::row_at_y_below(
            metrics,
            metrics.editor_top_y_px,
            scroll_offset,
            row_count,
            y_px,
        )
    }

    pub fn row_at_y_below(
        metrics: &LayoutMetrics,
        content_top_y_px: f32,
        scroll_offset: usize,
        row_count: usize,
        y_px: f32,
    ) -> Option<usize> {
        if !metrics.sidebar_visible
            || metrics.sidebar_w_px <= 0.0
            || row_count == 0
            || !y_px.is_finite()
            || !content_top_y_px.is_finite()
        {
            return None;
        }
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        if y_px < top_y_px || y_px >= metrics.editor_bottom_y_px {
            return None;
        }
        let scale = sanitize_scale(metrics.scale_factor);
        let max_visible_rows = Self::max_visible_rows_below_y(metrics, top_y_px);
        if max_visible_rows == 0 {
            return None;
        }
        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let rel_row = ((y_px - top_y_px) / row_height_px).floor() as usize;
        if rel_row >= max_visible_rows {
            return None;
        }
        let max_scroll = row_count.saturating_sub(max_visible_rows);
        let clamped_scroll = scroll_offset.min(max_scroll);
        let idx = clamped_scroll + rel_row;
        (idx < row_count).then_some(idx)
    }
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}
