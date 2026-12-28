use lumen_core::symbols_fallback::StickyScrollHeader;

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL, PaneRect};

#[derive(Debug, Clone, PartialEq)]
pub struct StickyScrollRowLayout {
    pub line: usize,
    pub end_line: usize,
    pub depth: usize,
    pub text: String,
    pub line_number_text: String,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct StickyScrollLayout {
    pub panel_rect_px: [f32; 4],
    pub bottom_border_rect_px: [f32; 4],
    pub row_height_px: f32,
    pub rows: Vec<StickyScrollRowLayout>,
}

impl StickyScrollLayout {
    pub fn compute_for_pane(
        pane: &PaneRect,
        headers: &[StickyScrollHeader],
        line_height_logical: f32,
        scale_factor: f32,
    ) -> Option<Self> {
        let full_x = pane.pane_rect_px[0];
        let full_w = pane.pane_rect_px[2];
        let top_y = pane.editor_top_y_px;
        let avail_h = (pane.editor_bottom_y_px - pane.editor_top_y_px).max(0.0);
        Self::compute(
            [full_x, top_y, full_w, avail_h],
            pane.text_origin_x_px,
            headers,
            line_height_logical,
            scale_factor,
        )
    }

    pub fn compute(
        area_rect_px: [f32; 4],
        text_origin_x_px: f32,
        headers: &[StickyScrollHeader],
        line_height_logical: f32,
        scale_factor: f32,
    ) -> Option<Self> {
        if headers.is_empty() {
            return None;
        }
        let scale = sanitize_scale(scale_factor);
        let lh = if line_height_logical.is_finite() && line_height_logical > 0.0 {
            line_height_logical
        } else {
            LINE_HEIGHT_LOGICAL
        };
        let [ax, ay, aw, ah] = sanitize_rect(area_rect_px);
        if aw <= 0.0 || ah <= 0.0 {
            return None;
        }

        let row_height_px = (lh * scale).round().max(1.0);
        // Reserve at least one editor row below sticky scroll when pane has space.
        let max_sticky_h = (ah * 0.45).max(0.0);
        let max_fit = (max_sticky_h / row_height_px).floor().max(0.0) as usize;
        let count = headers.len().min(max_fit);
        if count == 0 {
            return None;
        }

        let panel_h = (count as f32 * row_height_px).min(ah);
        let panel_rect_px = [ax, ay, aw, panel_h];
        let border_h = if panel_h >= 1.0 { 1.0 } else { panel_h };
        let bottom_border_rect_px = [ax, ay + (panel_h - border_h).max(0.0), aw, border_h];

        let origin_x = if text_origin_x_px.is_finite() {
            text_origin_x_px.clamp(ax, ax + aw)
        } else {
            ax
        };
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;
        let avail_text_w = ((ax + aw) - origin_x - 8.0 * scale).max(0.0);
        let max_chars = (avail_text_w / cell_w_px).floor().max(0.0) as usize;

        let mut rows = Vec::with_capacity(count);
        for (idx, header) in headers.iter().take(count).enumerate() {
            let ry = ay + idx as f32 * row_height_px;
            let rect_px = [ax, ry, aw, row_height_px];
            let text = truncate_header(&header.display_text, max_chars);
            let left = origin_x.round() as i32;
            let top = ry.round() as i32;
            let right = ((ax + aw).round() as i32).max(left);
            let bottom = ((ry + row_height_px).round() as i32).max(top);

            rows.push(StickyScrollRowLayout {
                line: header.line,
                end_line: header.end_line,
                depth: header.depth,
                text,
                line_number_text: (header.line + 1).to_string(),
                rect_px,
                text_origin_px: [origin_x, ry],
                bounds_px: [left, top, right, bottom],
            });
        }

        Some(Self {
            panel_rect_px,
            bottom_border_rect_px,
            row_height_px,
            rows,
        })
    }

    pub fn height_px(&self) -> f32 {
        self.panel_rect_px[3]
    }

    /// Returns the 0-based line number of the sticky header at `(x_px, y_px)`, if any.
    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for row in &self.rows {
            let [rx, ry, rw, rh] = row.rect_px;
            if rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
            {
                return Some(row.line);
            }
        }
        None
    }
}

fn truncate_header(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let mut out: String = text.chars().take(max_chars - 3).collect();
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

fn sanitize_rect(rect: [f32; 4]) -> [f32; 4] {
    let x = if rect[0].is_finite() { rect[0] } else { 0.0 };
    let y = if rect[1].is_finite() { rect[1] } else { 0.0 };
    let w = if rect[2].is_finite() && rect[2] > 0.0 {
        rect[2]
    } else {
        0.0
    };
    let h = if rect[3].is_finite() && rect[3] > 0.0 {
        rect[3]
    } else {
        0.0
    };
    [x, y, w, h]
}
