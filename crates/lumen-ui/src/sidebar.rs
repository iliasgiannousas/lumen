use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lumen_core::file_tree::GitIgnoreMode;
use lumen_core::git::{GitFileStatusKind, GitStatusBadge, git_badge_for_status};
use lumen_core::{FileTree, normalize_path};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics, MONO_CELL_WIDTH_LOGICAL};
use crate::file_icons::{FileIconSpec, file_icon_for_path};

pub const SIDEBAR_DEFAULT_WIDTH_LOGICAL: f32 = 240.0;
pub const SIDEBAR_MIN_WIDTH_LOGICAL: f32 = 192.0;
pub const SIDEBAR_MAX_WIDTH_LOGICAL: f32 = 480.0;
pub const SIDEBAR_HEADER_HEIGHT_LOGICAL: f32 = 24.0;
pub const SIDEBAR_ROW_HEIGHT_LOGICAL: f32 = 22.0;
pub const SIDEBAR_PAD_X_LOGICAL: f32 = 10.0;
pub const SIDEBAR_INDENT_LOGICAL: f32 = 14.0;
pub const SIDEBAR_RESIZE_HANDLE_LOGICAL: f32 = 4.0;
pub const SIDEBAR_FILTER_BAR_HEIGHT_LOGICAL: f32 = 26.0;
pub const SIDEBAR_FILTER_BAR_GAP_LOGICAL: f32 = 4.0;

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

    pub fn compute_rich(
        tree: &FileTree,
        metrics: &LayoutMetrics,
        options: &SidebarRichOptions<'_>,
    ) -> Option<SidebarRichLayout> {
        if !metrics.sidebar_visible
            || metrics.sidebar_w_px <= 0.0
            || metrics.sidebar_rect_px[3] <= 0.0
            || !options.content_top_y_px.is_finite()
        {
            return None;
        }

        let scale = sanitize_scale(metrics.scale_factor);
        let top_y_px = options
            .content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);

        let show_filter_bar = options.filter_active || !tree.filter_query().is_empty();
        let pad_x_px = (SIDEBAR_PAD_X_LOGICAL * scale).round();
        let bar_x = metrics.sidebar_rect_px[0];
        let bar_w = metrics.sidebar_w_px;

        let (filter_bar, tree_top_y_px) = if show_filter_bar {
            let gap_px = (SIDEBAR_FILTER_BAR_GAP_LOGICAL * scale).round();
            let filter_h_px = (SIDEBAR_FILTER_BAR_HEIGHT_LOGICAL * scale).round().max(1.0);
            let filter_y = top_y_px + gap_px;
            let inner_w = (bar_w - pad_x_px * 2.0).max(1.0);
            let border_rect_px = [bar_x + pad_x_px, filter_y, inner_w, filter_h_px];
            let inset = 1.0_f32.max(scale.round().min(2.0));
            let rect_px = [
                border_rect_px[0] + inset,
                border_rect_px[1] + inset,
                (border_rect_px[2] - inset * 2.0).max(1.0),
                (border_rect_px[3] - inset * 2.0).max(1.0),
            ];
            let text_v_pad = ((filter_h_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
            let text_origin_px = [rect_px[0] + (6.0 * scale).round(), filter_y + text_v_pad];
            let bounds_px = [
                border_rect_px[0].round() as i32,
                border_rect_px[1].round() as i32,
                ((border_rect_px[0] + border_rect_px[2]).round() as i32)
                    .max(border_rect_px[0].round() as i32),
                ((border_rect_px[1] + border_rect_px[3]).round() as i32)
                    .max(border_rect_px[1].round() as i32),
            ];
            let next_top = (filter_y + filter_h_px + gap_px).min(metrics.editor_bottom_y_px);
            (
                Some(SidebarFilterBarLayout {
                    visible: true,
                    rect_px,
                    border_rect_px,
                    text_origin_px,
                    bounds_px,
                    query: tree.filter_query().to_string(),
                    placeholder: "Filter files...",
                    is_focused: options.filter_active,
                }),
                next_top,
            )
        } else {
            (None, top_y_px)
        };

        let max_visible_rows = Self::max_visible_rows_below_y(metrics, tree_top_y_px);
        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let indent_px = SIDEBAR_INDENT_LOGICAL * scale;
        let accent_bar_w_px = (2.0 * scale).round().max(2.0).min(bar_w);
        let text_v_pad_px = ((row_height_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;

        let all_rows = tree.rows();
        let (scroll_offset, end_idx) = if max_visible_rows == 0 || all_rows.is_empty() {
            (0, 0)
        } else {
            let max_scroll = all_rows.len().saturating_sub(max_visible_rows);
            let start = tree.scroll_offset().min(max_scroll);
            let end = (start + max_visible_rows).min(all_rows.len());
            (start, end)
        };

        let active_norm = options.active_file.map(normalize_path);
        let drop_target_norm = options.drop_target_path.map(normalize_path);
        let normalized_git_statuses: Option<HashMap<PathBuf, GitFileStatusKind>> =
            options.git_statuses.map(|map| {
                map.iter()
                    .map(|(path, kind)| (normalize_path(path), *kind))
                    .collect()
            });

        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        let mut selected_bg_rect_px = None;
        let mut selected_accent_rect_px = None;
        let mut drop_target_rect_px = None;

        for (vis_idx, row) in all_rows[scroll_offset..end_idx].iter().enumerate() {
            let index = scroll_offset + vis_idx;
            let prefix = if row.is_dir {
                if row.is_expanded { "▾ " } else { "▸ " }
            } else {
                "  "
            };
            let norm_row_path = normalize_path(&row.path);
            let role = if row.is_dir {
                SidebarRowRole::Directory
            } else if active_norm
                .as_ref()
                .is_some_and(|active| *active == norm_row_path)
            {
                SidebarRowRole::ActiveFile
            } else {
                SidebarRowRole::File
            };

            let is_selected = index == tree.selected_index();
            let row_y_px = tree_top_y_px + vis_idx as f32 * row_height_px;
            let rect_px = [bar_x, row_y_px, bar_w, row_height_px];
            let base_text_x_px = bar_x + pad_x_px + row.depth as f32 * indent_px;
            let text_y_px = row_y_px + text_v_pad_px;
            let accent_bar_rect_px = if is_selected {
                let bar = [bar_x, row_y_px, accent_bar_w_px, row_height_px];
                selected_bg_rect_px = Some(rect_px);
                selected_accent_rect_px = Some(bar);
                Some(bar)
            } else {
                None
            };

            let meta = tree.row_meta(index).unwrap_or_default();
            let is_dimmed = meta.is_ignored && tree.gitignore_mode() == GitIgnoreMode::Dim;
            let icon = file_icon_for_path(&row.path, row.is_dir);

            let (icon_rect_px, icon_text_origin_px, name_offset_x) = if options.show_file_icons {
                let chevron_w = 2.0 * cell_w_px;
                let badge_chars = icon.tag.chars().count().max(1) as f32;
                let badge_pad = (4.0 * scale).round();
                let badge_w = (badge_chars * cell_w_px + badge_pad * 2.0).round();
                let badge_h = (row_height_px - 4.0 * scale).max(10.0);
                let badge_x = base_text_x_px + chevron_w;
                let badge_y = row_y_px + ((row_height_px - badge_h) * 0.5).max(0.0);
                let icon_text_x = badge_x + badge_pad;
                let icon_text_y = text_y_px;
                (
                    Some([badge_x, badge_y, badge_w, badge_h]),
                    Some([icon_text_x, icon_text_y]),
                    chevron_w + badge_w + (6.0 * scale).round(),
                )
            } else {
                (None, None, 0.0)
            };

            let text_x_px = if options.show_file_icons {
                base_text_x_px + name_offset_x
            } else {
                base_text_x_px
            };

            let git_status = options.git_statuses.and_then(|map| {
                map.get(&row.path).copied().or_else(|| {
                    normalized_git_statuses
                        .as_ref()
                        .and_then(|norm_map| norm_map.get(&norm_row_path).copied())
                })
            });
            let git_badge = git_status.map(git_badge_for_status);
            let badge_reserve_px = if git_badge.is_some() {
                (cell_w_px + (8.0 * scale).round()).max(14.0 * scale)
            } else {
                0.0
            };
            let git_badge_origin_px =
                git_badge.map(|_| [(bar_x + bar_w - pad_x_px - cell_w_px).max(bar_x), text_y_px]);

            let text_right_px = (bar_x + bar_w - pad_x_px - badge_reserve_px)
                .max(bar_x)
                .round() as i32;
            let text_bounds_px = [
                bar_x.round() as i32,
                row_y_px.round() as i32,
                text_right_px.max(bar_x.round() as i32),
                ((row_y_px + row_height_px).round() as i32).max(row_y_px.round() as i32),
            ];

            let is_drop_target = drop_target_norm
                .as_ref()
                .is_some_and(|target| *target == norm_row_path);
            let drop_indicator_rect_px = if is_drop_target {
                let indicator = [bar_x, row_y_px, bar_w, row_height_px];
                drop_target_rect_px = Some(indicator);
                Some(indicator)
            } else {
                None
            };

            let base = SidebarRowView {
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
            };

            rows.push(SidebarRichRowView {
                base,
                path: row.path.clone(),
                is_dir: row.is_dir,
                icon,
                icon_rect_px,
                icon_text_origin_px,
                git_badge,
                git_badge_origin_px,
                text_bounds_px,
                is_ignored: meta.is_ignored,
                is_dotfile: meta.is_dotfile,
                is_dimmed,
                is_drop_target,
                drop_indicator_rect_px,
            });
        }

        let left = bar_x.round() as i32;
        let top = tree_top_y_px.round() as i32;
        let right = ((bar_x + bar_w - pad_x_px).round() as i32).max(left);
        let bottom = (metrics.editor_bottom_y_px.round() as i32).max(top);

        Some(SidebarRichLayout {
            panel_rect_px: metrics.sidebar_rect_px,
            border_rect_px: metrics.sidebar_border_rect_px,
            bounds_px: [left, top, right, bottom],
            tree_top_y_px,
            row_height_px,
            max_visible_rows,
            scroll_offset,
            filter_bar,
            selected_bg_rect_px,
            selected_accent_rect_px,
            drop_target_rect_px,
            rows,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarRichHitTarget {
    FilterBar,
    Row(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarFilterBarLayout {
    pub visible: bool,
    pub rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
    pub query: String,
    pub placeholder: &'static str,
    pub is_focused: bool,
}

#[derive(Debug, Clone)]
pub struct SidebarRichOptions<'a> {
    pub active_file: Option<&'a Path>,
    pub content_top_y_px: f32,
    pub show_file_icons: bool,
    pub filter_active: bool,
    pub git_statuses: Option<&'a HashMap<PathBuf, GitFileStatusKind>>,
    pub drop_target_path: Option<&'a Path>,
}

impl Default for SidebarRichOptions<'_> {
    fn default() -> Self {
        Self {
            active_file: None,
            content_top_y_px: 0.0,
            show_file_icons: true,
            filter_active: false,
            git_statuses: None,
            drop_target_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarRichRowView {
    pub base: SidebarRowView,
    pub path: PathBuf,
    pub is_dir: bool,
    pub icon: FileIconSpec,
    pub icon_rect_px: Option<[f32; 4]>,
    pub icon_text_origin_px: Option<[f32; 2]>,
    pub git_badge: Option<GitStatusBadge>,
    pub git_badge_origin_px: Option<[f32; 2]>,
    pub text_bounds_px: [i32; 4],
    pub is_ignored: bool,
    pub is_dotfile: bool,
    pub is_dimmed: bool,
    pub is_drop_target: bool,
    pub drop_indicator_rect_px: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SidebarRichLayout {
    pub panel_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub bounds_px: [i32; 4],
    pub tree_top_y_px: f32,
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub filter_bar: Option<SidebarFilterBarLayout>,
    pub selected_bg_rect_px: Option<[f32; 4]>,
    pub selected_accent_rect_px: Option<[f32; 4]>,
    pub drop_target_rect_px: Option<[f32; 4]>,
    pub rows: Vec<SidebarRichRowView>,
}

impl SidebarRichLayout {
    pub fn row_at_y(&self, y_px: f32) -> Option<usize> {
        if !y_px.is_finite() {
            return None;
        }
        for row in &self.rows {
            let [_, ry, _, rh] = row.base.rect_px;
            if y_px >= ry && y_px < ry + rh {
                return Some(row.base.index);
            }
        }
        None
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<SidebarRichHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if let Some(filter) = &self.filter_bar
            && rect_contains(filter.border_rect_px, x_px, y_px)
        {
            return Some(SidebarRichHitTarget::FilterBar);
        }
        for row in &self.rows {
            if rect_contains(row.base.rect_px, x_px, y_px) {
                return Some(SidebarRichHitTarget::Row(row.base.index));
            }
        }
        None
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
