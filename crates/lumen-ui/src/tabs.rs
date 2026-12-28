use std::path::Path;

use lumen_core::{TabInfo, TabMeta};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL, TAB_BAR_HEIGHT_LOGICAL};
use crate::file_icons::{FileIconSpec, file_icon_for_path};

pub const MIN_TAB_W_LOGICAL: f32 = 64.0;
pub const MIN_PINNED_TAB_W_LOGICAL: f32 = 52.0;
pub const PREFERRED_MIN_TAB_W_LOGICAL: f32 = 120.0;
pub const MAX_TAB_W_LOGICAL: f32 = 200.0;
pub const TAB_PAD_X_LOGICAL: f32 = 10.0;
pub const SPLIT_BADGE_PAD_X_LOGICAL: f32 = 8.0;
pub const TAB_CLOSE_BTN_W_LOGICAL: f32 = 16.0;
pub const TAB_PIN_BADGE_W_LOGICAL: f32 = 14.0;
pub const TAB_ICON_BADGE_W_LOGICAL: f32 = 22.0;
pub const TAB_ICON_GAP_LOGICAL: f32 = 6.0;

fn tab_icon_badge_width_logical(tag: &str) -> f32 {
    let chars = tag.chars().count().max(1) as f32;
    (chars * MONO_CELL_WIDTH_LOGICAL)
        .ceil()
        .max(TAB_ICON_BADGE_W_LOGICAL)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplitBadgeLayout {
    pub number: usize,
    pub label: String,
    pub rect_px: [f32; 4],
    pub separator_rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
}

pub fn split_badge_partition(
    bar_rect_px: [f32; 4],
    pane_number: Option<usize>,
    scale_factor: f32,
) -> (Option<SplitBadgeLayout>, [f32; 4]) {
    let Some(number) = pane_number else {
        return (None, bar_rect_px);
    };
    let scale = sanitize_scale(scale_factor);
    let bx = if bar_rect_px[0].is_finite() {
        bar_rect_px[0]
    } else {
        0.0
    };
    let by = if bar_rect_px[1].is_finite() {
        bar_rect_px[1]
    } else {
        0.0
    };
    let bw = if bar_rect_px[2].is_finite() && bar_rect_px[2] > 0.0 {
        bar_rect_px[2]
    } else {
        0.0
    };
    let bh = if bar_rect_px[3].is_finite() && bar_rect_px[3] > 0.0 {
        bar_rect_px[3]
    } else {
        0.0
    };
    if bw <= 0.0 || bh <= 0.0 {
        return (None, [bx, by, bw, bh]);
    }

    let label = format!("#{number}");
    let chars = label.chars().count() as f32;
    let badge_w_logical = chars * MONO_CELL_WIDTH_LOGICAL + 2.0 * SPLIT_BADGE_PAD_X_LOGICAL;
    let badge_w_px = (badge_w_logical * scale).round().max(1.0);
    if bw <= badge_w_px {
        return (None, [bx, by, bw, bh]);
    }

    let pad_x_px = (SPLIT_BADGE_PAD_X_LOGICAL * scale).round();
    let text_top_px = by + ((bh - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
    let text_origin_x = (bx + pad_x_px).min(bx + badge_w_px);
    let bounds_left_i = bx.round() as i32;
    let bounds_top_i = by.round() as i32;
    let bounds_right_i = ((bx + badge_w_px).round() as i32).max(bounds_left_i);
    let bounds_bottom_i = ((by + bh).round() as i32).max(bounds_top_i);

    let badge = SplitBadgeLayout {
        number,
        label,
        rect_px: [bx, by, badge_w_px, bh],
        separator_rect_px: [(bx + badge_w_px - 1.0).max(bx), by, 1.0, bh],
        text_origin_px: [text_origin_x, text_top_px],
        bounds_px: [bounds_left_i, bounds_top_i, bounds_right_i, bounds_bottom_i],
    };
    let tabs_rect_px = [bx + badge_w_px, by, (bw - badge_w_px).max(0.0), bh];
    (Some(badge), tabs_rect_px)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabItemLayout {
    pub index: usize,
    pub tab_id: u64,
    pub rect_px: [f32; 4],
    pub underline_rect_px: Option<[f32; 4]>,
    pub separator_rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
    pub truncated_name: String,
    pub is_dirty: bool,
    pub is_active: bool,
    pub is_pinned: bool,
    pub is_preview: bool,
    pub icon: Option<FileIconSpec>,
    pub icon_rect_px: Option<[f32; 4]>,
    pub pin_rect_px: Option<[f32; 4]>,
    pub close_rect_px: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabDragState {
    pub source_index: usize,
    pub tab_id: u64,
    pub is_pinned: bool,
    pub current_x_px: f32,
    pub current_y_px: f32,
    pub grab_offset_x_px: f32,
    pub tab_width_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabDragVisual {
    pub ghost_rect_px: [f32; 4],
    pub drop_index: usize,
    pub indicator_x_px: f32,
    pub indicator_rect_px: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabBarLayout {
    pub bar_rect_px: [f32; 4],
    pub bottom_border_rect_px: [f32; 4],
    pub items: Vec<TabItemLayout>,
}

impl TabBarLayout {
    pub fn compute(tabs: &[TabInfo], screen_w_px: f32, scale_factor: f32) -> Self {
        let scale = sanitize_scale(scale_factor);
        let screen_w = if screen_w_px.is_finite() && screen_w_px > 0.0 {
            screen_w_px
        } else {
            0.0
        };
        let tab_bar_h_px = (TAB_BAR_HEIGHT_LOGICAL * scale).round().max(1.0);
        Self::compute_in_rect(tabs, [0.0, 0.0, screen_w, tab_bar_h_px], scale_factor)
    }

    pub fn compute_in_rect(tabs: &[TabInfo], bar_rect_px: [f32; 4], scale_factor: f32) -> Self {
        let scale = sanitize_scale(scale_factor);
        let bx = if bar_rect_px[0].is_finite() {
            bar_rect_px[0]
        } else {
            0.0
        };
        let by = if bar_rect_px[1].is_finite() {
            bar_rect_px[1]
        } else {
            0.0
        };
        let bw = if bar_rect_px[2].is_finite() && bar_rect_px[2] > 0.0 {
            bar_rect_px[2]
        } else {
            0.0
        };
        let bh = if bar_rect_px[3].is_finite() && bar_rect_px[3] > 0.0 {
            bar_rect_px[3]
        } else {
            0.0
        };
        let bar_rect_px = [bx, by, bw, bh];
        let border_h = if bh >= 1.0 { 1.0 } else { bh };
        let bottom_border_rect_px = [bx, by + (bh - border_h).max(0.0), bw, border_h];

        if tabs.is_empty() || bw <= 0.0 || bh <= 0.0 {
            return Self {
                bar_rect_px,
                bottom_border_rect_px,
                items: Vec::new(),
            };
        }

        let bar_w_logical = bw / scale;
        let preferred_widths: Vec<f32> = tabs
            .iter()
            .map(|tab| {
                let dirty_cells = if tab.is_dirty { 2.0 } else { 0.0 };
                let chars = tab.file_name.chars().count() as f32;
                let w = (chars + dirty_cells) * MONO_CELL_WIDTH_LOGICAL + 2.0 * TAB_PAD_X_LOGICAL;
                w.clamp(PREFERRED_MIN_TAB_W_LOGICAL, MAX_TAB_W_LOGICAL)
            })
            .collect();
        let total_pref: f32 = preferred_widths.iter().sum();

        let (start_idx, widths_logical): (usize, Vec<f32>) = if total_pref <= bar_w_logical {
            (0, preferred_widths)
        } else if tabs.len() as f32 * MIN_TAB_W_LOGICAL <= bar_w_logical {
            let min_total = tabs.len() as f32 * MIN_TAB_W_LOGICAL;
            let extra_avail = (bar_w_logical - min_total).max(0.0);
            let extra_pref = (total_pref - min_total).max(0.0);
            let widths = if extra_pref > 0.0 {
                preferred_widths
                    .into_iter()
                    .map(|p| {
                        MIN_TAB_W_LOGICAL
                            + (p - MIN_TAB_W_LOGICAL).max(0.0) * (extra_avail / extra_pref)
                    })
                    .collect()
            } else {
                vec![bar_w_logical / tabs.len() as f32; tabs.len()]
            };
            (0, widths)
        } else {
            let max_visible = (bar_w_logical / MIN_TAB_W_LOGICAL).floor().max(1.0) as usize;
            let count = tabs.len().min(max_visible);
            let active_pos = tabs.iter().position(|t| t.is_active).unwrap_or(0);
            let mut start = active_pos.saturating_sub(count / 2);
            if start + count > tabs.len() {
                start = tabs.len() - count;
            }
            let w_each = (bar_w_logical / count as f32).min(MAX_TAB_W_LOGICAL);
            (start, vec![w_each; count])
        };

        let underline_h = (2.0 * scale).round().max(2.0).min(bh);
        let pad_x_px = (TAB_PAD_X_LOGICAL * scale).round();
        let text_top_px = by + ((bh - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;

        let mut items = Vec::with_capacity(widths_logical.len());
        let mut cum_logical = 0.0f32;

        for (offset, w_logical) in widths_logical.into_iter().enumerate() {
            let tab = &tabs[start_idx + offset];
            let x_px = bx + (cum_logical * scale).round();
            cum_logical += w_logical;
            let next_x_px = (bx + (cum_logical * scale).round()).min(bx + bw);
            let w_px = (next_x_px - x_px).max(0.0);
            if w_px <= 0.0 {
                continue;
            }

            let rect_px = [x_px, by, w_px, bh];
            let underline_rect_px = if tab.is_active {
                Some([x_px, by + bh - underline_h, w_px, underline_h])
            } else {
                None
            };
            let separator_x = (x_px + w_px - 1.0).max(x_px);
            let separator_rect_px = [separator_x, by, 1.0, bh];

            let text_origin_x = (x_px + pad_x_px).min(x_px + w_px);
            let text_origin_px = [text_origin_x, text_top_px];

            let bounds_right_px = (x_px + w_px - pad_x_px).max(text_origin_x);
            let bounds_left_i = text_origin_x.round() as i32;
            let bounds_top_i = by.round() as i32;
            let bounds_px = [
                bounds_left_i,
                bounds_top_i,
                (bounds_right_px.round() as i32).max(bounds_left_i),
                ((by + bh).round() as i32).max(bounds_top_i),
            ];

            let avail_text_w_px = (w_px - 2.0 * pad_x_px).max(0.0);
            let dirty_reserve_px = if tab.is_dirty { 2.0 * cell_w_px } else { 0.0 };
            let name_avail_px = (avail_text_w_px - dirty_reserve_px).max(0.0);
            let max_name_chars = (name_avail_px / cell_w_px).floor().max(0.0) as usize;
            let truncated_name = truncate_file_name(&tab.file_name, max_name_chars);

            items.push(TabItemLayout {
                index: tab.index,
                tab_id: tab.tab_id,
                rect_px,
                underline_rect_px,
                separator_rect_px,
                text_origin_px,
                bounds_px,
                truncated_name,
                is_dirty: tab.is_dirty,
                is_active: tab.is_active,
                is_pinned: false,
                is_preview: false,
                icon: None,
                icon_rect_px: None,
                pin_rect_px: None,
                close_rect_px: None,
            });
        }

        Self {
            bar_rect_px,
            bottom_border_rect_px,
            items,
        }
    }

    pub fn compute_meta(
        tabs: &[TabMeta],
        screen_w_px: f32,
        scale_factor: f32,
        show_icons: bool,
    ) -> Self {
        let scale = sanitize_scale(scale_factor);
        let screen_w = if screen_w_px.is_finite() && screen_w_px > 0.0 {
            screen_w_px
        } else {
            0.0
        };
        let tab_bar_h_px = (TAB_BAR_HEIGHT_LOGICAL * scale).round().max(1.0);
        Self::compute_meta_in_rect(
            tabs,
            [0.0, 0.0, screen_w, tab_bar_h_px],
            scale_factor,
            show_icons,
        )
    }

    pub fn compute_meta_in_rect(
        tabs: &[TabMeta],
        bar_rect_px: [f32; 4],
        scale_factor: f32,
        show_icons: bool,
    ) -> Self {
        let scale = sanitize_scale(scale_factor);
        let bx = if bar_rect_px[0].is_finite() {
            bar_rect_px[0]
        } else {
            0.0
        };
        let by = if bar_rect_px[1].is_finite() {
            bar_rect_px[1]
        } else {
            0.0
        };
        let bw = if bar_rect_px[2].is_finite() && bar_rect_px[2] > 0.0 {
            bar_rect_px[2]
        } else {
            0.0
        };
        let bh = if bar_rect_px[3].is_finite() && bar_rect_px[3] > 0.0 {
            bar_rect_px[3]
        } else {
            0.0
        };
        let bar_rect_px = [bx, by, bw, bh];
        let border_h = if bh >= 1.0 { 1.0 } else { bh };
        let bottom_border_rect_px = [bx, by + (bh - border_h).max(0.0), bw, border_h];

        if tabs.is_empty() || bw <= 0.0 || bh <= 0.0 {
            return Self {
                bar_rect_px,
                bottom_border_rect_px,
                items: Vec::new(),
            };
        }

        let bar_w_logical = bw / scale;
        let icons: Vec<Option<FileIconSpec>> = tabs
            .iter()
            .map(|tab| {
                if show_icons {
                    let icon_path = tab
                        .path
                        .as_deref()
                        .unwrap_or_else(|| Path::new(&tab.info.file_name));
                    Some(file_icon_for_path(icon_path, false))
                } else {
                    None
                }
            })
            .collect();
        let preferred_widths: Vec<f32> = tabs
            .iter()
            .zip(icons.iter())
            .map(|(tab, icon)| {
                let dirty_cells = if tab.info.is_dirty { 2.0 } else { 0.0 };
                let chars = tab.info.file_name.chars().count() as f32;
                let extra_badges = if tab.is_pinned {
                    TAB_PIN_BADGE_W_LOGICAL
                } else {
                    TAB_CLOSE_BTN_W_LOGICAL
                } + icon.map_or(0.0, |spec| {
                    tab_icon_badge_width_logical(spec.tag) + TAB_ICON_GAP_LOGICAL
                });
                let w = (chars + dirty_cells) * MONO_CELL_WIDTH_LOGICAL
                    + 2.0 * TAB_PAD_X_LOGICAL
                    + extra_badges;
                if tab.is_pinned {
                    w.clamp(MIN_PINNED_TAB_W_LOGICAL, 150.0)
                } else {
                    w.clamp(PREFERRED_MIN_TAB_W_LOGICAL, MAX_TAB_W_LOGICAL)
                }
            })
            .collect();
        let total_pref: f32 = preferred_widths.iter().sum();

        let min_widths: Vec<f32> = tabs
            .iter()
            .map(|t| {
                if t.is_pinned {
                    MIN_PINNED_TAB_W_LOGICAL
                } else {
                    MIN_TAB_W_LOGICAL
                }
            })
            .collect();
        let min_total: f32 = min_widths.iter().sum();

        let (start_idx, widths_logical): (usize, Vec<f32>) = if total_pref <= bar_w_logical {
            (0, preferred_widths)
        } else if min_total <= bar_w_logical {
            let extra_avail = (bar_w_logical - min_total).max(0.0);
            let extra_pref: f32 = preferred_widths
                .iter()
                .zip(min_widths.iter())
                .map(|(p, m)| (p - m).max(0.0))
                .sum();
            let widths = if extra_pref > 0.0 {
                preferred_widths
                    .into_iter()
                    .zip(min_widths.iter())
                    .map(|(p, &m)| m + (p - m).max(0.0) * (extra_avail / extra_pref))
                    .collect()
            } else {
                vec![bar_w_logical / tabs.len() as f32; tabs.len()]
            };
            (0, widths)
        } else {
            let max_visible = (bar_w_logical / MIN_TAB_W_LOGICAL).floor().max(1.0) as usize;
            let count = tabs.len().min(max_visible);
            let active_pos = tabs.iter().position(|t| t.info.is_active).unwrap_or(0);
            let mut start = active_pos.saturating_sub(count / 2);
            if start + count > tabs.len() {
                start = tabs.len() - count;
            }
            let w_each = (bar_w_logical / count as f32).min(MAX_TAB_W_LOGICAL);
            (start, vec![w_each; count])
        };

        let underline_h = (2.0 * scale).round().max(2.0).min(bh);
        let pad_x_px = (TAB_PAD_X_LOGICAL * scale).round();
        let text_top_px = by + ((bh - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;
        let pin_w_px = (TAB_PIN_BADGE_W_LOGICAL * scale).round();
        let icon_gap_px = (TAB_ICON_GAP_LOGICAL * scale).round();
        let close_w_px = (TAB_CLOSE_BTN_W_LOGICAL * scale).round();

        let mut items = Vec::with_capacity(widths_logical.len());
        let mut cum_logical = 0.0f32;

        for (offset, w_logical) in widths_logical.into_iter().enumerate() {
            let tab = &tabs[start_idx + offset];
            let x_px = bx + (cum_logical * scale).round();
            cum_logical += w_logical;
            let next_x_px = (bx + (cum_logical * scale).round()).min(bx + bw);
            let w_px = (next_x_px - x_px).max(0.0);
            if w_px <= 0.0 {
                continue;
            }

            let rect_px = [x_px, by, w_px, bh];
            let underline_rect_px = if tab.info.is_active {
                Some([x_px, by + bh - underline_h, w_px, underline_h])
            } else {
                None
            };
            let separator_x = (x_px + w_px - 1.0).max(x_px);
            let separator_rect_px = [separator_x, by, 1.0, bh];

            let mut content_left_px = x_px + pad_x_px;
            let mut content_right_px = (x_px + w_px - pad_x_px).max(content_left_px);

            let pin_rect_px = if tab.is_pinned && (content_right_px - content_left_px) > pin_w_px {
                let r = [content_left_px, by, pin_w_px, bh];
                content_left_px += pin_w_px;
                Some(r)
            } else {
                None
            };

            let icon = icons[start_idx + offset];
            let icon_rect_px = if let Some(spec) = icon {
                let icon_w_px = (tab_icon_badge_width_logical(spec.tag) * scale).round();
                if (content_right_px - content_left_px) > icon_w_px + icon_gap_px {
                    let r = [content_left_px, by, icon_w_px, bh];
                    content_left_px += icon_w_px + icon_gap_px;
                    Some(r)
                } else {
                    None
                }
            } else {
                None
            };

            let close_rect_px = if !tab.is_pinned
                && (content_right_px - content_left_px) > close_w_px + cell_w_px
            {
                let close_x = (content_right_px - close_w_px).max(content_left_px);
                content_right_px = close_x;
                Some([close_x, by, close_w_px, bh])
            } else {
                None
            };

            let text_origin_x = content_left_px.min(x_px + w_px);
            let text_origin_px = [text_origin_x, text_top_px];

            let bounds_left_i = text_origin_x.round() as i32;
            let bounds_top_i = by.round() as i32;
            let bounds_px = [
                bounds_left_i,
                bounds_top_i,
                (content_right_px.round() as i32).max(bounds_left_i),
                ((by + bh).round() as i32).max(bounds_top_i),
            ];

            let avail_text_w_px = (content_right_px - text_origin_x).max(0.0);
            let dirty_reserve_px = if tab.info.is_dirty {
                2.0 * cell_w_px
            } else {
                0.0
            };
            let name_avail_px = (avail_text_w_px - dirty_reserve_px).max(0.0);
            let max_name_chars = (name_avail_px / cell_w_px).floor().max(0.0) as usize;
            let truncated_name = truncate_file_name(&tab.info.file_name, max_name_chars);

            items.push(TabItemLayout {
                index: tab.info.index,
                tab_id: tab.info.tab_id,
                rect_px,
                underline_rect_px,
                separator_rect_px,
                text_origin_px,
                bounds_px,
                truncated_name,
                is_dirty: tab.info.is_dirty,
                is_active: tab.info.is_active,
                is_pinned: tab.is_pinned,
                is_preview: tab.is_preview,
                icon,
                icon_rect_px,
                pin_rect_px,
                close_rect_px,
            });
        }

        Self {
            bar_rect_px,
            bottom_border_rect_px,
            items,
        }
    }

    pub fn hit_test_close(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for item in &self.items {
            if let Some([rx, ry, rw, rh]) = item.close_rect_px
                && rw > 0.0
                && rh > 0.0
                && x_px >= rx
                && x_px < rx + rw
                && y_px >= ry
                && y_px < ry + rh
            {
                return Some(item.index);
            }
        }
        None
    }

    pub fn hit_test_pin(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for item in &self.items {
            if let Some([rx, ry, rw, rh]) = item.pin_rect_px
                && rw > 0.0
                && rh > 0.0
                && x_px >= rx
                && x_px < rx + rw
                && y_px >= ry
                && y_px < ry + rh
            {
                return Some(item.index);
            }
        }
        None
    }

    /// Computes ghost tab rectangle and constrained target `drop_index` / insertion bar
    /// while dragging a tab across the tab bar. Pinned tabs are constrained to `0..pinned_count`
    /// and unpinned tabs to `pinned_count..`.
    pub fn compute_drag_visual(
        &self,
        drag: &TabDragState,
        pinned_count: usize,
    ) -> Option<TabDragVisual> {
        if self.items.is_empty()
            || !drag.current_x_px.is_finite()
            || !drag.tab_width_px.is_finite()
            || self.bar_rect_px[2] <= 0.0
            || self.bar_rect_px[3] <= 0.0
        {
            return None;
        }

        let [bx, by, bw, bh] = self.bar_rect_px;
        let ghost_w = drag.tab_width_px.clamp(1.0, bw);
        let raw_ghost_x = drag.current_x_px - drag.grab_offset_x_px;
        let ghost_x = raw_ghost_x.clamp(bx, (bx + bw - ghost_w).max(bx));
        let ghost_rect_px = [ghost_x, by, ghost_w, bh];

        let group_items: Vec<&TabItemLayout> = if drag.is_pinned {
            self.items.iter().filter(|i| i.is_pinned).collect()
        } else {
            self.items.iter().filter(|i| !i.is_pinned).collect()
        };

        if group_items.is_empty() {
            let fallback_idx = if drag.is_pinned { 0 } else { pinned_count };
            let indicator_x = if drag.is_pinned {
                bx
            } else {
                self.items
                    .iter()
                    .take(pinned_count)
                    .next_back()
                    .map_or(bx, |item| item.rect_px[0] + item.rect_px[2])
            };
            return Some(TabDragVisual {
                ghost_rect_px,
                drop_index: fallback_idx,
                indicator_x_px: indicator_x,
                indicator_rect_px: [indicator_x, by, 2.0, bh],
            });
        }

        let cursor_x = drag.current_x_px.clamp(bx, bx + bw);
        let last_item = group_items.last().expect("non-empty");
        let mut insertion_slot = last_item.index + 1;
        let mut indicator_x = last_item.rect_px[0] + last_item.rect_px[2];

        for item in &group_items {
            let mid_x = item.rect_px[0] + item.rect_px[2] * 0.5;
            if cursor_x < mid_x {
                insertion_slot = item.index;
                indicator_x = item.rect_px[0];
                break;
            }
        }

        let mut drop_index = if drag.source_index < insertion_slot {
            insertion_slot.saturating_sub(1)
        } else {
            insertion_slot
        };

        // Clamp drop index strictly inside the pinned or unpinned partition.
        if drag.is_pinned {
            let max_pin = pinned_count.saturating_sub(1);
            drop_index = drop_index.min(max_pin);
        } else {
            let max_idx = last_item.index.max(pinned_count);
            drop_index = drop_index.clamp(pinned_count, max_idx);
        }

        let clamped_ind_x = indicator_x.clamp(bx, (bx + bw - 2.0).max(bx));
        Some(TabDragVisual {
            ghost_rect_px,
            drop_index,
            indicator_x_px: clamped_ind_x,
            indicator_rect_px: [clamped_ind_x, by, 2.0, bh],
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if y_px < self.bar_rect_px[1] || y_px >= self.bar_rect_px[1] + self.bar_rect_px[3] {
            return None;
        }
        for item in &self.items {
            let [rx, ry, rw, rh] = item.rect_px;
            if x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh {
                return Some(item.index);
            }
        }
        None
    }
}

fn truncate_file_name(name: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let char_count = name.chars().count();
    if char_count <= max_chars {
        return name.to_string();
    }
    if max_chars <= 3 {
        return name.chars().take(max_chars).collect();
    }
    let mut out: String = name.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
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

    fn make_tab(index: usize, name: &str, is_dirty: bool, is_active: bool) -> TabInfo {
        TabInfo {
            index,
            tab_id: (index + 1) as u64,
            file_name: name.to_string(),
            is_dirty,
            is_active,
        }
    }

    #[test]
    fn empty_and_zero_width_handle_cleanly() {
        let layout = TabBarLayout::compute(&[], 1280.0, 1.0);
        assert!(layout.items.is_empty());
        assert_eq!(layout.bar_rect_px, [0.0, 0.0, 1280.0, 28.0]);
        assert_eq!(layout.hit_test(10.0, 10.0), None);

        let tabs = vec![make_tab(0, "main.rs", false, true)];
        let zero = TabBarLayout::compute(&tabs, 0.0, 1.0);
        assert!(zero.items.is_empty());
        assert_eq!(zero.hit_test(0.0, 0.0), None);
    }

    #[test]
    fn dirty_indicator_reserved_before_truncation() {
        let tabs = vec![make_tab(
            0,
            "very_long_filename_exceeding_tab_width_rust.rs",
            true,
            true,
        )];
        let layout = TabBarLayout::compute(&tabs, 1280.0, 1.0);
        assert_eq!(layout.items.len(), 1);
        let item = &layout.items[0];
        assert!(item.truncated_name.ends_with("..."));
        let total_chars = item.truncated_name.chars().count() + 2; // " •"
        let avail_px = (item.bounds_px[2] - item.bounds_px[0]) as f32;
        assert!(
            total_chars as f32 * MONO_CELL_WIDTH_LOGICAL <= avail_px + 1.0,
            "dirty indicator overflowed bounds: total_chars={total_chars}, avail_px={avail_px}"
        );
    }

    #[test]
    fn many_tabs_window_around_active_at_320px() {
        let tabs: Vec<TabInfo> = (0..10)
            .map(|i| make_tab(i, &format!("file_{i}.rs"), i == 7, i == 7))
            .collect();
        let layout = TabBarLayout::compute(&tabs, 320.0, 1.0);
        assert_eq!(layout.items.len(), 5);
        assert!(
            layout
                .items
                .iter()
                .any(|item| item.index == 7 && item.is_active)
        );
        for item in &layout.items {
            assert!(item.rect_px[0] >= 0.0);
            assert!(item.rect_px[0] + item.rect_px[2] <= 320.0);
        }
    }

    #[test]
    fn split_badge_partition_reserves_left_badge_only_when_numbered() {
        let bar = [100.0, 0.0, 400.0, 28.0];
        let (none_badge, full_rect) = split_badge_partition(bar, None, 1.0);
        assert!(none_badge.is_none());
        assert_eq!(full_rect, bar);

        let (badge, tabs_rect) = split_badge_partition(bar, Some(2), 1.0);
        let badge = badge.expect("badge present");
        assert_eq!(badge.number, 2);
        assert_eq!(badge.label, "#2");
        assert_eq!(badge.rect_px[0], 100.0);
        assert_eq!(badge.rect_px[3], 28.0);
        assert_eq!(tabs_rect[0], badge.rect_px[0] + badge.rect_px[2]);
        assert_eq!(tabs_rect[2], bar[2] - badge.rect_px[2]);

        let (narrow_badge, narrow_rect) =
            split_badge_partition([0.0, 0.0, 12.0, 28.0], Some(1), 1.0);
        assert!(narrow_badge.is_none());
        assert_eq!(narrow_rect, [0.0, 0.0, 12.0, 28.0]);
    }

    #[test]
    fn tab_icon_badge_fits_tag_and_leaves_gap_before_text() {
        let tabs = vec![
            TabMeta {
                info: make_tab(0, "config.ini", false, true),
                path: Some(std::path::PathBuf::from("/tmp/config.ini")),
                is_pinned: false,
                is_preview: true,
            },
            TabMeta {
                info: make_tab(1, "App.tsx", false, false),
                path: Some(std::path::PathBuf::from("/tmp/App.tsx")),
                is_pinned: false,
                is_preview: false,
            },
            TabMeta {
                info: make_tab(2, "main.rs", false, false),
                path: Some(std::path::PathBuf::from("/tmp/main.rs")),
                is_pinned: false,
                is_preview: false,
            },
        ];

        for scale in [1.0_f32, 1.5, 2.0] {
            let layout = TabBarLayout::compute_meta(&tabs, 1280.0 * scale, scale, true);
            assert_eq!(layout.items.len(), 3);
            for item in &layout.items {
                let icon = item.icon.expect("icon spec present");
                let ir = item.icon_rect_px.expect("icon rect present");
                let min_tag_w_px =
                    icon.tag.chars().count() as f32 * MONO_CELL_WIDTH_LOGICAL * scale;
                assert!(
                    ir[2] + 0.5 >= min_tag_w_px,
                    "icon badge width {} too narrow for '{}' ({}px) at scale {}",
                    ir[2],
                    icon.tag,
                    min_tag_w_px,
                    scale
                );
                let icon_right_px = ir[0] + ir[2];
                let expected_gap_px = (TAB_ICON_GAP_LOGICAL * scale).round();
                assert!(
                    item.text_origin_px[0] >= icon_right_px + expected_gap_px - 0.5,
                    "tab '{}' text {} overlaps icon right {} at scale {}",
                    item.truncated_name,
                    item.text_origin_px[0],
                    icon_right_px,
                    scale
                );
            }
        }
    }
}
