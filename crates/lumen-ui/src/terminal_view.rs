use lumen_term::{TermInputMode, TermKey, TermModifiers, TermSnapshot, encode_key};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

use crate::editor_view::{FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

pub const TERMINAL_PAD_X_LOGICAL: f32 = 8.0;
pub const TERMINAL_PAD_Y_LOGICAL: f32 = 6.0;
pub const TERMINAL_SCROLLBAR_WIDTH_LOGICAL: f32 = 8.0;
pub const TERMINAL_SCROLLBAR_MARGIN_LOGICAL: f32 = 2.0;
pub const TERMINAL_SCROLLBAR_MIN_THUMB_LOGICAL: f32 = 24.0;
pub const TERMINAL_SCROLLBAR_GUTTER_LOGICAL: f32 =
    TERMINAL_SCROLLBAR_WIDTH_LOGICAL + 2.0 * TERMINAL_SCROLLBAR_MARGIN_LOGICAL;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalScrollbarLayout {
    pub track_rect_px: [f32; 4],
    pub thumb_rect_px: [f32; 4],
    pub hit_rect_px: [f32; 4],
    pub scrollback_len: usize,
    pub scrollback_offset: usize,
    pub visible_rows: usize,
}

impl TerminalScrollbarLayout {
    pub fn track_rect(body_rect_px: [f32; 4], scale_factor: f32) -> Option<[f32; 4]> {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        let [bx, by, bw, bh] = body_rect_px;
        if !bx.is_finite() || !by.is_finite() || !bw.is_finite() || !bh.is_finite() {
            return None;
        }
        let margin_px = (TERMINAL_SCROLLBAR_MARGIN_LOGICAL * scale).round();
        let track_w_px = (TERMINAL_SCROLLBAR_WIDTH_LOGICAL * scale).round().max(6.0);
        let track_h_px = (bh - 2.0 * margin_px).max(0.0);
        if bw < track_w_px + 2.0 * margin_px || track_h_px < 4.0 {
            return None;
        }

        let track_x_px = bx + bw - track_w_px - margin_px;
        let track_y_px = by + margin_px;
        Some([track_x_px, track_y_px, track_w_px, track_h_px])
    }

    pub fn compute(
        body_rect_px: [f32; 4],
        scrollback_len: usize,
        scrollback_offset: usize,
        visible_rows: usize,
        scale_factor: f32,
    ) -> Option<Self> {
        if scrollback_len == 0 || visible_rows == 0 {
            return None;
        }
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        let [bx, by, bw, _bh] = body_rect_px;
        let [track_x_px, track_y_px, track_w_px, track_h_px] =
            Self::track_rect(body_rect_px, scale)?;
        let hit_pad_px = (4.0 * scale).round();
        let hit_x_px = (track_x_px - hit_pad_px).max(bx);
        let hit_w_px = (bx + bw - hit_x_px).max(0.0);

        let total_rows = visible_rows.saturating_add(scrollback_len) as f32;
        let min_thumb_h_px = (TERMINAL_SCROLLBAR_MIN_THUMB_LOGICAL * scale)
            .round()
            .min(track_h_px);
        let raw_thumb_h_px = (visible_rows as f32 / total_rows) * track_h_px;
        let thumb_h_px = raw_thumb_h_px.clamp(min_thumb_h_px, track_h_px);
        let max_travel_px = (track_h_px - thumb_h_px).max(0.0);

        let clamped_offset = scrollback_offset.min(scrollback_len);
        // offset == 0 is bottom (live view), offset == scrollback_len is top (oldest line).
        let top_ratio = (scrollback_len - clamped_offset) as f32 / scrollback_len as f32;
        let thumb_y_px = track_y_px + top_ratio * max_travel_px;

        Some(Self {
            track_rect_px: [track_x_px, track_y_px, track_w_px, track_h_px],
            thumb_rect_px: [track_x_px, thumb_y_px, track_w_px, thumb_h_px],
            hit_rect_px: [hit_x_px, by, hit_w_px, body_rect_px[3]],
            scrollback_len,
            scrollback_offset: clamped_offset,
            visible_rows,
        })
    }

    pub fn hit_test_track(&self, x_px: f32, y_px: f32) -> bool {
        if !x_px.is_finite() || !y_px.is_finite() {
            return false;
        }
        let [hx, hy, hw, hh] = self.hit_rect_px;
        x_px >= hx && x_px < hx + hw && y_px >= hy && y_px < hy + hh
    }

    pub fn hit_test_thumb(&self, x_px: f32, y_px: f32) -> bool {
        if !x_px.is_finite() || !y_px.is_finite() {
            return false;
        }
        let [hx, _, hw, _] = self.hit_rect_px;
        let [_, ty, _, th] = self.thumb_rect_px;
        x_px >= hx && x_px < hx + hw && y_px >= ty && y_px < ty + th
    }

    pub fn scrollback_offset_for_thumb_top(&self, thumb_top_y_px: f32) -> usize {
        if !thumb_top_y_px.is_finite() || self.scrollback_len == 0 {
            return 0;
        }
        let max_travel_px = (self.track_rect_px[3] - self.thumb_rect_px[3]).max(0.0);
        if max_travel_px <= f32::EPSILON {
            return 0;
        }
        let top_ratio = ((thumb_top_y_px - self.track_rect_px[1]) / max_travel_px).clamp(0.0, 1.0);
        ((1.0 - top_ratio) * self.scrollback_len as f32)
            .round()
            .clamp(0.0, self.scrollback_len as f32) as usize
    }

    pub fn scrollback_offset_for_click(&self, y_px: f32) -> usize {
        self.scrollback_offset_for_thumb_top(y_px - self.thumb_rect_px[3] * 0.5)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalGridMetrics {
    pub rows: u16,
    pub cols: u16,
    pub font_size_logical: f32,
    pub line_height_logical: f32,
    pub cell_w_logical: f32,
    pub cell_w_px: f32,
    pub cell_h_px: f32,
    pub origin_x_px: f32,
    pub origin_y_px: f32,
    pub body_rect_px: [f32; 4],
    pub body_bounds_px: [i32; 4],
}

impl TerminalGridMetrics {
    pub fn default_cell_width_logical(font_size_logical: f32) -> f32 {
        let fs = if font_size_logical.is_finite() && font_size_logical > 0.0 {
            font_size_logical
        } else {
            FONT_SIZE_LOGICAL
        };
        fs * (MONO_CELL_WIDTH_LOGICAL / FONT_SIZE_LOGICAL)
    }

    pub fn compute(
        body_rect_px: [f32; 4],
        font_size_logical: f32,
        line_height_logical: f32,
        measured_cell_w_logical: Option<f32>,
        scale_factor: f32,
    ) -> Self {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        let fs = if font_size_logical.is_finite() && font_size_logical > 0.0 {
            font_size_logical.clamp(8.0, 48.0)
        } else {
            FONT_SIZE_LOGICAL
        };
        let lh = if line_height_logical.is_finite() && line_height_logical > 0.0 {
            line_height_logical.clamp(10.0, 72.0)
        } else {
            LINE_HEIGHT_LOGICAL
        };
        let cell_w_logical = measured_cell_w_logical
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or_else(|| Self::default_cell_width_logical(fs));

        let bx = if body_rect_px[0].is_finite() {
            body_rect_px[0]
        } else {
            0.0
        };
        let by = if body_rect_px[1].is_finite() {
            body_rect_px[1]
        } else {
            0.0
        };
        let bw = if body_rect_px[2].is_finite() && body_rect_px[2] > 0.0 {
            body_rect_px[2]
        } else {
            0.0
        };
        let bh = if body_rect_px[3].is_finite() && body_rect_px[3] > 0.0 {
            body_rect_px[3]
        } else {
            0.0
        };
        let clean_rect = [bx, by, bw, bh];

        let pad_x_px = (TERMINAL_PAD_X_LOGICAL * scale).round();
        let pad_right_px = (TERMINAL_SCROLLBAR_GUTTER_LOGICAL * scale)
            .round()
            .max(pad_x_px);
        let pad_y_px = (TERMINAL_PAD_Y_LOGICAL * scale).round();
        let origin_x_px = bx + pad_x_px;
        let origin_y_px = by + pad_y_px;

        let cell_w_px = (cell_w_logical * scale).max(1.0);
        let cell_h_px = (lh * scale).max(1.0);

        let inner_w_px = (bw - pad_x_px - pad_right_px).max(0.0);
        let inner_h_px = (bh - 2.0 * pad_y_px).max(0.0);

        let cols = ((inner_w_px / cell_w_px).floor().max(1.0)).min(u16::MAX as f32) as u16;
        let rows = ((inner_h_px / cell_h_px).floor().max(1.0)).min(u16::MAX as f32) as u16;

        let b_left = bx.round() as i32;
        let b_top = by.round() as i32;
        let b_right = ((bx + bw).round() as i32).max(b_left);
        let b_bottom = ((by + bh).round() as i32).max(b_top);

        Self {
            rows: rows.max(1),
            cols: cols.max(1),
            font_size_logical: fs,
            line_height_logical: lh,
            cell_w_logical,
            cell_w_px,
            cell_h_px,
            origin_x_px,
            origin_y_px,
            body_rect_px: clean_rect,
            body_bounds_px: [b_left, b_top, b_right, b_bottom],
        }
    }

    pub fn pixel_to_cell(&self, x_px: f32, y_px: f32) -> Option<(u16, u16)> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let grid_w = self.cols as f32 * self.cell_w_px;
        let grid_h = self.rows as f32 * self.cell_h_px;
        if x_px < self.origin_x_px
            || x_px >= self.origin_x_px + grid_w
            || y_px < self.origin_y_px
            || y_px >= self.origin_y_px + grid_h
        {
            return None;
        }
        let col = ((x_px - self.origin_x_px) / self.cell_w_px)
            .floor()
            .clamp(0.0, (self.cols - 1) as f32) as u16;
        let row = ((y_px - self.origin_y_px) / self.cell_h_px)
            .floor()
            .clamp(0.0, (self.rows - 1) as f32) as u16;
        Some((row, col))
    }

    pub fn pixel_to_cell_clamped(&self, x_px: f32, y_px: f32) -> Option<(u16, u16)> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let [bx, by, bw, bh] = self.body_rect_px;
        if bw <= 0.0 || bh <= 0.0 || x_px < bx || x_px >= bx + bw || y_px < by || y_px >= by + bh {
            return None;
        }
        let col = ((x_px - self.origin_x_px) / self.cell_w_px)
            .floor()
            .clamp(0.0, (self.cols - 1) as f32) as u16;
        let row = ((y_px - self.origin_y_px) / self.cell_h_px)
            .floor()
            .clamp(0.0, (self.rows - 1) as f32) as u16;
        Some((row, col))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalSelection {
    anchor: Option<(u16, u16)>,
    cursor: Option<(u16, u16)>,
}

impl TerminalSelection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.cursor = None;
    }

    pub fn start(&mut self, row: u16, col: u16) {
        self.anchor = Some((row, col));
        self.cursor = Some((row, col));
    }

    pub fn set_range(&mut self, anchor: (u16, u16), cursor: (u16, u16)) {
        self.anchor = Some(anchor);
        self.cursor = Some(cursor);
    }

    pub fn update(&mut self, row: u16, col: u16) {
        if self.anchor.is_some() {
            self.cursor = Some((row, col));
        }
    }

    pub fn anchor(&self) -> Option<(u16, u16)> {
        self.anchor
    }

    pub fn cursor(&self) -> Option<(u16, u16)> {
        self.cursor
    }

    pub fn is_active(&self) -> bool {
        self.normalized_range().is_some()
    }

    pub fn normalized_range(&self) -> Option<((u16, u16), (u16, u16))> {
        let a = self.anchor?;
        let b = self.cursor?;
        if a == b {
            return None;
        }
        if a <= b { Some((a, b)) } else { Some((b, a)) }
    }

    pub fn selection_quads(&self, grid: &TerminalGridMetrics) -> Vec<[f32; 4]> {
        let Some(((r0, c0), (r1, c1))) = self.normalized_range() else {
            return Vec::new();
        };
        if grid.rows == 0 || grid.cols == 0 {
            return Vec::new();
        }
        let r0 = r0.min(grid.rows - 1);
        let r1 = r1.min(grid.rows - 1);
        let [bx, by, bw, bh] = grid.body_rect_px;
        if bw <= 0.0 || bh <= 0.0 {
            return Vec::new();
        }

        let mut quads = Vec::with_capacity((r1 - r0 + 1) as usize);
        for r in r0..=r1 {
            let cs = if r == r0 { c0.min(grid.cols) } else { 0 };
            let ce = if r == r1 {
                c1.min(grid.cols)
            } else {
                grid.cols
            };
            if ce > cs {
                let x = grid.origin_x_px + cs as f32 * grid.cell_w_px;
                let y = grid.origin_y_px + r as f32 * grid.cell_h_px;
                let w = (ce - cs) as f32 * grid.cell_w_px;
                let h = grid.cell_h_px;

                let x0 = x.max(bx);
                let y0 = y.max(by);
                let x1 = (x + w).min(bx + bw);
                let y1 = (y + h).min(by + bh);
                if x1 > x0 && y1 > y0 {
                    quads.push([x0, y0, x1 - x0, y1 - y0]);
                }
            }
        }
        quads
    }

    pub fn extract_selected_text(
        snapshot: &TermSnapshot,
        range: ((u16, u16), (u16, u16)),
    ) -> String {
        if snapshot.rows == 0 || snapshot.cols == 0 || snapshot.lines.is_empty() {
            return String::new();
        }
        let ((r0, c0), (r1, c1)) = if range.0 <= range.1 {
            range
        } else {
            (range.1, range.0)
        };
        if (r0, c0) == (r1, c1) {
            return String::new();
        }

        let max_row = (snapshot.lines.len() - 1) as u16;
        if r0 > max_row {
            return String::new();
        }
        let r1_clamped = r1.min(max_row);

        let mut extracted_lines = Vec::with_capacity((r1_clamped - r0 + 1) as usize);
        for r in r0..=r1_clamped {
            let cs = if r == r0 { c0.min(snapshot.cols) } else { 0 };
            let ce = if r == r1_clamped {
                c1.min(snapshot.cols)
            } else {
                snapshot.cols
            };
            if let Some(row_snap) = snapshot.lines.get(r as usize) {
                extracted_lines.push(row_snap.slice_columns(cs, ce));
            } else {
                extracted_lines.push(String::new());
            }
        }
        extracted_lines.join("\n")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalSplitAxis {
    Right,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalPaneRect {
    pub pane_id: u64,
    pub pane_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub body_rect_px: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalDividerLayout {
    pub path: Vec<bool>,
    pub axis: TerminalSplitAxis,
    pub line_rect_px: [f32; 4],
    pub hit_rect_px: [f32; 4],
    pub container_rect_px: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalSplitNode {
    Leaf(u64),
    Split {
        axis: TerminalSplitAxis,
        ratio: f32,
        first: Box<TerminalSplitNode>,
        second: Box<TerminalSplitNode>,
    },
}

impl TerminalSplitNode {
    pub fn split_leaf(&mut self, target_id: u64, axis: TerminalSplitAxis, new_id: u64) -> bool {
        match self {
            Self::Leaf(id) if *id == target_id => {
                let existing = *id;
                *self = Self::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Self::Leaf(existing)),
                    second: Box::new(Self::Leaf(new_id)),
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_leaf(target_id, axis, new_id)
                    || second.split_leaf(target_id, axis, new_id)
            }
        }
    }

    pub fn remove_leaf(&mut self, target_id: u64) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                if matches!(first.as_ref(), Self::Leaf(id) if *id == target_id) {
                    let promoted = (**second).clone();
                    *self = promoted;
                    return true;
                }
                if matches!(second.as_ref(), Self::Leaf(id) if *id == target_id) {
                    let promoted = (**first).clone();
                    *self = promoted;
                    return true;
                }
                first.remove_leaf(target_id) || second.remove_leaf(target_id)
            }
        }
    }

    pub fn leaf_ids(&self, out: &mut Vec<u64>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { first, second, .. } => {
                first.leaf_ids(out);
                second.leaf_ids(out);
            }
        }
    }

    pub fn layout(
        &self,
        rect_px: [f32; 4],
        header_h_px: f32,
        out_panes: &mut Vec<TerminalPaneRect>,
        out_dividers: &mut Vec<[f32; 4]>,
    ) {
        let [x, y, w, h] = rect_px;
        match self {
            Self::Leaf(pane_id) => {
                let hdr_h = header_h_px.clamp(0.0, h.max(0.0));
                let body_h = (h - hdr_h).max(0.0);
                out_panes.push(TerminalPaneRect {
                    pane_id: *pane_id,
                    pane_rect_px: [x, y, w.max(0.0), h.max(0.0)],
                    header_rect_px: [x, y, w.max(0.0), hdr_h],
                    body_rect_px: [x, y + hdr_h, w.max(0.0), body_h],
                });
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let r = if ratio.is_finite() {
                    ratio.clamp(0.15, 0.85)
                } else {
                    0.5
                };
                match axis {
                    TerminalSplitAxis::Right => {
                        let divider_w = if w >= 3.0 { 1.0 } else { 0.0 };
                        let usable_w = (w - divider_w).max(0.0);
                        let first_w = (usable_w * r).round();
                        let second_w = (usable_w - first_w).max(0.0);
                        first.layout([x, y, first_w, h], header_h_px, out_panes, out_dividers);
                        if divider_w > 0.0 {
                            out_dividers.push([x + first_w, y, divider_w, h.max(0.0)]);
                        }
                        second.layout(
                            [x + first_w + divider_w, y, second_w, h],
                            header_h_px,
                            out_panes,
                            out_dividers,
                        );
                    }
                    TerminalSplitAxis::Down => {
                        let divider_h = if h >= 3.0 { 1.0 } else { 0.0 };
                        let usable_h = (h - divider_h).max(0.0);
                        let first_h = (usable_h * r).round();
                        let second_h = (usable_h - first_h).max(0.0);
                        first.layout([x, y, w, first_h], header_h_px, out_panes, out_dividers);
                        if divider_h > 0.0 {
                            out_dividers.push([x, y + first_h, w.max(0.0), divider_h]);
                        }
                        second.layout(
                            [x, y + first_h + divider_h, w, second_h],
                            header_h_px,
                            out_panes,
                            out_dividers,
                        );
                    }
                }
            }
        }
    }

    pub fn layout_dividers(
        &self,
        rect_px: [f32; 4],
        scale_factor: f32,
        out: &mut Vec<TerminalDividerLayout>,
    ) {
        let mut path = Vec::new();
        self.layout_dividers_inner(rect_px, scale_factor, &mut path, out);
    }

    fn layout_dividers_inner(
        &self,
        rect_px: [f32; 4],
        scale_factor: f32,
        path: &mut Vec<bool>,
        out: &mut Vec<TerminalDividerLayout>,
    ) {
        let Self::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return;
        };
        let [x, y, w, h] = rect_px;
        let sf = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let hit_half = (4.0 * sf).max(3.0);
        let r = if ratio.is_finite() {
            ratio.clamp(0.15, 0.85)
        } else {
            0.5
        };
        match axis {
            TerminalSplitAxis::Right => {
                let divider_w = if w >= 3.0 { 1.0 } else { 0.0 };
                let usable_w = (w - divider_w).max(0.0);
                let first_w = (usable_w * r).round();
                let second_w = (usable_w - first_w).max(0.0);
                if divider_w > 0.0 {
                    let div_x = x + first_w;
                    out.push(TerminalDividerLayout {
                        path: path.clone(),
                        axis: *axis,
                        line_rect_px: [div_x, y, divider_w, h.max(0.0)],
                        hit_rect_px: [div_x - hit_half, y, divider_w + hit_half * 2.0, h.max(0.0)],
                        container_rect_px: rect_px,
                    });
                }
                path.push(false);
                first.layout_dividers_inner([x, y, first_w, h], sf, path, out);
                path.pop();
                path.push(true);
                second.layout_dividers_inner(
                    [x + first_w + divider_w, y, second_w, h],
                    sf,
                    path,
                    out,
                );
                path.pop();
            }
            TerminalSplitAxis::Down => {
                let divider_h = if h >= 3.0 { 1.0 } else { 0.0 };
                let usable_h = (h - divider_h).max(0.0);
                let first_h = (usable_h * r).round();
                let second_h = (usable_h - first_h).max(0.0);
                if divider_h > 0.0 {
                    let div_y = y + first_h;
                    out.push(TerminalDividerLayout {
                        path: path.clone(),
                        axis: *axis,
                        line_rect_px: [x, div_y, w.max(0.0), divider_h],
                        hit_rect_px: [x, div_y - hit_half, w.max(0.0), divider_h + hit_half * 2.0],
                        container_rect_px: rect_px,
                    });
                }
                path.push(false);
                first.layout_dividers_inner([x, y, w, first_h], sf, path, out);
                path.pop();
                path.push(true);
                second.layout_dividers_inner(
                    [x, y + first_h + divider_h, w, second_h],
                    sf,
                    path,
                    out,
                );
                path.pop();
            }
        }
    }

    pub fn set_ratio_at_path(&mut self, path: &[bool], ratio: f32) -> bool {
        if !ratio.is_finite() {
            return false;
        }
        let clamped = ratio.clamp(0.15, 0.85);
        match (self, path.split_first()) {
            (Self::Split { ratio: r, .. }, None) => {
                if (*r - clamped).abs() <= f32::EPSILON {
                    return false;
                }
                *r = clamped;
                true
            }
            (Self::Split { first, .. }, Some((false, rest))) => {
                first.set_ratio_at_path(rest, clamped)
            }
            (Self::Split { second, .. }, Some((true, rest))) => {
                second.set_ratio_at_path(rest, clamped)
            }
            _ => false,
        }
    }
}

fn is_term_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/' | ':' | '~')
}

fn snapshot_char_at(snapshot: &TermSnapshot, row: u16, col: u16) -> char {
    snapshot
        .lines
        .get(row as usize)
        .map(|line| {
            let s = line.slice_columns(col, col.saturating_add(1));
            s.chars().next().unwrap_or(' ')
        })
        .unwrap_or(' ')
}

pub fn find_word_bounds(snapshot: &TermSnapshot, row: u16, col: u16) -> ((u16, u16), (u16, u16)) {
    if snapshot.rows == 0 || snapshot.cols == 0 || snapshot.lines.is_empty() {
        return ((row, col), (row, col));
    }
    let row = row.min(snapshot.rows - 1);
    let col = col.min(snapshot.cols - 1);
    let target = snapshot_char_at(snapshot, row, col);
    let is_word = is_term_word_char(target);
    let mut start = col;
    while start > 0 && is_term_word_char(snapshot_char_at(snapshot, row, start - 1)) == is_word {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < snapshot.cols
        && is_term_word_char(snapshot_char_at(snapshot, row, end + 1)) == is_word
    {
        end += 1;
    }
    (
        (row, start),
        (row, end.saturating_add(1).min(snapshot.cols)),
    )
}

/// Walks the terminal grid from `pos` in `dir` (+1 right, -1 left) to the next
/// word boundary, mirroring Tern's `Ctrl+Shift+Left/Right` word selection.
pub fn word_edge(snapshot: &TermSnapshot, pos: (u16, u16), dir: isize) -> (u16, u16) {
    let rows = snapshot.rows as isize;
    let cols = snapshot.cols as isize;
    let total = rows * cols;
    if total <= 0 {
        return pos;
    }
    let char_at = |k: isize| -> char {
        let r = (k / cols) as u16;
        let c = (k % cols) as u16;
        snapshot_char_at(snapshot, r, c)
    };
    let mut i = (pos.0 as isize * cols + pos.1 as isize).clamp(0, total - 1);
    if dir > 0 {
        while i < total && !is_term_word_char(char_at(i)) {
            i += 1;
        }
        while i < total && is_term_word_char(char_at(i)) {
            i += 1;
        }
        let clamped = i.min(total);
        if clamped >= total {
            ((rows - 1) as u16, cols as u16)
        } else {
            ((clamped / cols) as u16, (clamped % cols) as u16)
        }
    } else {
        i -= 1;
        while i >= 0 && !is_term_word_char(char_at(i)) {
            i -= 1;
        }
        while i >= 0 && is_term_word_char(char_at(i)) {
            i -= 1;
        }
        let next = (i + 1).clamp(0, total - 1);
        ((next / cols) as u16, (next % cols) as u16)
    }
}

pub fn is_terminal_toggle_shortcut(
    logical_key: &Key,
    physical_key: Option<PhysicalKey>,
    mods: ModifiersState,
) -> bool {
    mods.control_key()
        && !mods.alt_key()
        && !mods.super_key()
        && !mods.shift_key()
        && (physical_key == Some(PhysicalKey::Code(KeyCode::Backquote))
            || matches!(logical_key, Key::Character(c) if c.as_str() == "`"))
}

pub fn winit_key_to_term_bytes(
    logical_key: &Key,
    _physical_key: Option<PhysicalKey>,
    text: Option<&str>,
    mods: ModifiersState,
    mode: TermInputMode,
) -> Option<Vec<u8>> {
    if mods.super_key() {
        return None;
    }

    let term_mods = TermModifiers {
        shift: mods.shift_key(),
        ctrl: mods.control_key(),
        alt: mods.alt_key(),
    };

    let mapped_named = match logical_key {
        Key::Named(NamedKey::Space) => Some(TermKey::Char(' ')),
        Key::Named(NamedKey::Enter) => Some(TermKey::Enter),
        Key::Named(NamedKey::Backspace) => Some(TermKey::Backspace),
        Key::Named(NamedKey::Tab) => Some(TermKey::Tab),
        Key::Named(NamedKey::Escape) => Some(TermKey::Escape),
        Key::Named(NamedKey::ArrowUp) => Some(TermKey::Up),
        Key::Named(NamedKey::ArrowDown) => Some(TermKey::Down),
        Key::Named(NamedKey::ArrowLeft) => Some(TermKey::Left),
        Key::Named(NamedKey::ArrowRight) => Some(TermKey::Right),
        Key::Named(NamedKey::Home) => Some(TermKey::Home),
        Key::Named(NamedKey::End) => Some(TermKey::End),
        Key::Named(NamedKey::PageUp) => Some(TermKey::PageUp),
        Key::Named(NamedKey::PageDown) => Some(TermKey::PageDown),
        Key::Named(NamedKey::Delete) => Some(TermKey::Delete),
        Key::Named(NamedKey::Insert) => Some(TermKey::Insert),
        Key::Named(NamedKey::F1) => Some(TermKey::F(1)),
        Key::Named(NamedKey::F2) => Some(TermKey::F(2)),
        Key::Named(NamedKey::F3) => Some(TermKey::F(3)),
        Key::Named(NamedKey::F4) => Some(TermKey::F(4)),
        Key::Named(NamedKey::F5) => Some(TermKey::F(5)),
        Key::Named(NamedKey::F6) => Some(TermKey::F(6)),
        Key::Named(NamedKey::F7) => Some(TermKey::F(7)),
        Key::Named(NamedKey::F8) => Some(TermKey::F(8)),
        Key::Named(NamedKey::F9) => Some(TermKey::F(9)),
        Key::Named(NamedKey::F10) => Some(TermKey::F(10)),
        Key::Named(NamedKey::F11) => Some(TermKey::F(11)),
        Key::Named(NamedKey::F12) => Some(TermKey::F(12)),
        _ => None,
    };

    if let Some(term_key) = mapped_named {
        return encode_key(term_key, term_mods, mode);
    }

    if mods.control_key() || mods.alt_key() {
        if let Key::Character(s) = logical_key
            && let Some(ch) = s.chars().next()
        {
            return encode_key(TermKey::Char(ch), term_mods, mode);
        }
        return None;
    }

    if let Some(t) = text
        && !t.is_empty()
    {
        return Some(t.as_bytes().to_vec());
    }

    if let Key::Character(s) = logical_key
        && !s.is_empty()
    {
        return Some(s.as_bytes().to_vec());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollbar_hidden_without_scrollback() {
        assert!(
            TerminalScrollbarLayout::compute([0.0, 0.0, 400.0, 200.0], 0, 0, 10, 1.0).is_none()
        );
        assert!(
            TerminalScrollbarLayout::compute([0.0, 0.0, 400.0, 200.0], 50, 0, 0, 1.0).is_none()
        );
        assert!(TerminalScrollbarLayout::compute([0.0, 0.0, 6.0, 200.0], 50, 0, 10, 1.0).is_none());
    }

    #[test]
    fn scrollbar_positions_and_hit_testing() {
        let body = [10.0, 20.0, 400.0, 204.0];
        let bottom = TerminalScrollbarLayout::compute(body, 100, 0, 20, 1.0).unwrap();
        let top = TerminalScrollbarLayout::compute(body, 100, 100, 20, 1.0).unwrap();
        let mid = TerminalScrollbarLayout::compute(body, 100, 50, 20, 1.0).unwrap();

        // Track sits inside right margin.
        assert_eq!(bottom.track_rect_px[0], 400.0);
        assert_eq!(bottom.track_rect_px[1], 22.0);
        assert_eq!(bottom.track_rect_px[2], 8.0);
        assert_eq!(bottom.track_rect_px[3], 200.0);

        // Track rect is always computable when body has enough room, even without scrollback.
        assert_eq!(
            TerminalScrollbarLayout::track_rect(body, 1.0),
            Some([400.0, 22.0, 8.0, 200.0])
        );

        // Thumb at bottom when offset == 0, at top when offset == scrollback_len.
        let bottom_edge = bottom.thumb_rect_px[1] + bottom.thumb_rect_px[3];
        let track_bottom = bottom.track_rect_px[1] + bottom.track_rect_px[3];
        assert!((bottom_edge - track_bottom).abs() < 0.01);
        assert!((top.thumb_rect_px[1] - top.track_rect_px[1]).abs() < 0.01);
        assert!(mid.thumb_rect_px[1] > top.thumb_rect_px[1]);
        assert!(mid.thumb_rect_px[1] < bottom.thumb_rect_px[1]);

        // Hit testing.
        assert!(bottom.hit_test_track(405.0, 50.0));
        assert!(!bottom.hit_test_track(200.0, 50.0));
        assert!(bottom.hit_test_thumb(405.0, bottom.thumb_rect_px[1] + 2.0));
        assert!(!bottom.hit_test_thumb(405.0, top.thumb_rect_px[1] + 2.0));

        // Round-trip thumb drag / click mapping.
        assert_eq!(
            top.scrollback_offset_for_thumb_top(top.thumb_rect_px[1]),
            100
        );
        assert_eq!(
            bottom.scrollback_offset_for_thumb_top(bottom.thumb_rect_px[1]),
            0
        );
        assert_eq!(
            mid.scrollback_offset_for_thumb_top(mid.thumb_rect_px[1]),
            50
        );
        assert_eq!(mid.scrollback_offset_for_click(top.track_rect_px[1]), 100);
        assert_eq!(mid.scrollback_offset_for_click(track_bottom), 0);
    }
}
