use std::collections::HashSet;

use lumen_core::OutlineSymbol;

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics, MONO_CELL_WIDTH_LOGICAL};
use crate::sidebar::{SIDEBAR_INDENT_LOGICAL, SIDEBAR_PAD_X_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL};

const OUTLINE_PAD_X_LOGICAL: f32 = 8.0;
const OUTLINE_PAD_Y_LOGICAL: f32 = 8.0;
const OUTLINE_FILTER_H_LOGICAL: f32 = 24.0;
const OUTLINE_GAP_LOGICAL: f32 = 6.0;
const OUTLINE_TOGGLE_W_LOGICAL: f32 = 16.0;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutlineCollapseKey {
    pub line: usize,
    pub utf16_col: u32,
    pub name: String,
}

impl OutlineCollapseKey {
    pub fn from_symbol(sym: &OutlineSymbol) -> Self {
        Self {
            line: sym.line,
            utf16_col: sym.utf16_col,
            name: sym.name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineVisibleRow {
    pub symbol_index: usize,
    pub depth: usize,
    pub has_children: bool,
    pub is_collapsed: bool,
    pub name: String,
    pub kind_tag: String,
    pub line: usize,
    pub utf16_col: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineHitTarget {
    FilterInput,
    ToggleCollapse(usize),
    SelectRow(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlinePanelState {
    filter_query: String,
    collapsed: HashSet<OutlineCollapseKey>,
    selected_index: usize,
    scroll_offset: usize,
}

impl OutlinePanelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn filter_query(&self) -> &str {
        &self.filter_query
    }

    pub fn set_filter_query(&mut self, query: impl Into<String>) {
        self.filter_query = query.into();
        self.selected_index = 0;
        self.scroll_offset = 0;
    }

    pub fn push_filter_char(&mut self, ch: char) {
        if !ch.is_control() {
            self.filter_query.push(ch);
            self.selected_index = 0;
            self.scroll_offset = 0;
        }
    }

    pub fn backspace_filter(&mut self) -> bool {
        if self.filter_query.pop().is_some() {
            self.selected_index = 0;
            self.scroll_offset = 0;
            true
        } else {
            false
        }
    }

    pub fn clear_filter(&mut self) -> bool {
        if self.filter_query.is_empty() {
            false
        } else {
            self.filter_query.clear();
            self.selected_index = 0;
            self.scroll_offset = 0;
            true
        }
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn is_collapsed(&self, sym: &OutlineSymbol) -> bool {
        self.collapsed
            .contains(&OutlineCollapseKey::from_symbol(sym))
    }

    pub fn set_collapsed(&mut self, sym: &OutlineSymbol, collapsed: bool) {
        let key = OutlineCollapseKey::from_symbol(sym);
        if collapsed {
            self.collapsed.insert(key);
        } else {
            self.collapsed.remove(&key);
        }
    }

    pub fn toggle_collapse(&mut self, sym: &OutlineSymbol) -> bool {
        let key = OutlineCollapseKey::from_symbol(sym);
        if self.collapsed.remove(&key) {
            false
        } else {
            self.collapsed.insert(key);
            true
        }
    }

    pub fn collapse_all(&mut self, symbols: &[OutlineSymbol]) {
        for (idx, sym) in symbols.iter().enumerate() {
            if symbol_has_children(symbols, idx) {
                self.collapsed.insert(OutlineCollapseKey::from_symbol(sym));
            }
        }
    }

    pub fn expand_all(&mut self) {
        self.collapsed.clear();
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

    /// Computes the flat list of visible outline rows after applying collapse state
    /// (when no filter is active) or case-insensitive filtering (when filter is non-empty).
    pub fn visible_rows(&self, symbols: &[OutlineSymbol]) -> Vec<OutlineVisibleRow> {
        let query = self.filter_query.trim().to_ascii_lowercase();
        let filtering = !query.is_empty();
        let mut out = Vec::new();
        let mut hidden_below_depth: Option<usize> = None;

        for (idx, sym) in symbols.iter().enumerate() {
            let has_children = symbol_has_children(symbols, idx);
            if filtering {
                let haystack_name = sym.name.to_ascii_lowercase();
                let haystack_crumb = sym.breadcrumb().to_ascii_lowercase();
                if fuzzy_or_substring_match(&query, &haystack_name)
                    || fuzzy_or_substring_match(&query, &haystack_crumb)
                {
                    out.push(OutlineVisibleRow {
                        symbol_index: idx,
                        depth: 0,
                        has_children,
                        is_collapsed: false,
                        name: sym.name.clone(),
                        kind_tag: sym.kind_tag.clone(),
                        line: sym.line,
                        utf16_col: sym.utf16_col,
                    });
                }
                continue;
            }

            if let Some(skip_depth) = hidden_below_depth {
                if sym.depth > skip_depth {
                    continue;
                }
                hidden_below_depth = None;
            }

            let is_collapsed = has_children && self.is_collapsed(sym);
            if is_collapsed {
                hidden_below_depth = Some(sym.depth);
            }

            out.push(OutlineVisibleRow {
                symbol_index: idx,
                depth: sym.depth,
                has_children,
                is_collapsed,
                name: sym.name.clone(),
                kind_tag: sym.kind_tag.clone(),
                line: sym.line,
                utf16_col: sym.utf16_col,
            });
        }
        out
    }
}

fn symbol_has_children(symbols: &[OutlineSymbol], idx: usize) -> bool {
    let Some(cur) = symbols.get(idx) else {
        return false;
    };
    symbols
        .get(idx + 1)
        .is_some_and(|next| next.depth > cur.depth)
}

fn fuzzy_or_substring_match(needle_lower: &str, haystack_lower: &str) -> bool {
    if haystack_lower.contains(needle_lower) {
        return true;
    }
    let mut chars = needle_lower.chars();
    let Some(mut target) = chars.next() else {
        return true;
    };
    for ch in haystack_lower.chars() {
        if ch == target {
            if let Some(next) = chars.next() {
                target = next;
            } else {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutlineRowLayout {
    pub visible_index: usize,
    pub symbol_index: usize,
    pub depth: usize,
    pub has_children: bool,
    pub is_collapsed: bool,
    pub name: String,
    pub kind_tag: String,
    pub line: usize,
    pub utf16_col: u32,
    pub display_text: String,
    pub is_selected: bool,
    pub rect_px: [f32; 4],
    pub toggle_rect_px: Option<[f32; 4]>,
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
    pub accent_bar_rect_px: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutlinePanelLayout {
    pub panel_rect_px: [f32; 4],
    pub border_rect_px: [f32; 4],
    pub filter_rect_px: [f32; 4],
    pub filter_border_rect_px: [f32; 4],
    pub filter_text_origin_px: [f32; 2],
    pub filter_bounds_px: [i32; 4],
    pub filter_display_text: String,
    pub filter_is_placeholder: bool,
    pub list_bounds_px: [i32; 4],
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub total_visible_rows: usize,
    pub rows: Vec<OutlineRowLayout>,
}

impl OutlinePanelLayout {
    pub fn max_visible_rows_below_y(metrics: &LayoutMetrics, content_top_y_px: f32) -> usize {
        if !content_top_y_px.is_finite() {
            return 0;
        }
        let scale = sanitize_scale(metrics.scale_factor);
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let header_h_px =
            (OUTLINE_PAD_Y_LOGICAL + OUTLINE_FILTER_H_LOGICAL + OUTLINE_GAP_LOGICAL) * scale;
        let list_top_y = (top_y_px + header_h_px).min(metrics.editor_bottom_y_px);
        let avail_h_logical = ((metrics.editor_bottom_y_px - list_top_y).max(0.0)) / scale;
        (avail_h_logical / SIDEBAR_ROW_HEIGHT_LOGICAL)
            .floor()
            .max(0.0) as usize
    }

    pub fn compute_below_y(
        symbols: &[OutlineSymbol],
        state: &OutlinePanelState,
        metrics: &LayoutMetrics,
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
        let top_y_px = content_top_y_px
            .max(metrics.editor_top_y_px)
            .min(metrics.editor_bottom_y_px);
        let sidebar_x = metrics.sidebar_rect_px[0];
        let sidebar_w = metrics.sidebar_w_px;
        let pad_x = (OUTLINE_PAD_X_LOGICAL * scale).round();
        let pad_y = (OUTLINE_PAD_Y_LOGICAL * scale).round();
        let filter_h = (OUTLINE_FILTER_H_LOGICAL * scale).round();
        let gap = (OUTLINE_GAP_LOGICAL * scale).round();

        let filter_w = (sidebar_w - 2.0 * pad_x).max(0.0);
        let filter_rect_px = [sidebar_x + pad_x, top_y_px + pad_y, filter_w, filter_h];
        let filter_border_rect_px = [
            filter_rect_px[0],
            filter_rect_px[1] + (filter_h - 1.0).max(0.0),
            filter_w,
            if filter_h >= 1.0 { 1.0 } else { 0.0 },
        ];
        let filter_text_v_pad = ((filter_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let filter_text_origin_px = [
            filter_rect_px[0] + (6.0 * scale).round(),
            filter_rect_px[1] + filter_text_v_pad,
        ];
        let filter_bounds_px = rect_bounds(
            filter_rect_px[0],
            filter_rect_px[1],
            filter_rect_px[0] + filter_rect_px[2],
            filter_rect_px[1] + filter_rect_px[3],
        );

        let filter_is_placeholder = state.filter_query().is_empty();
        let filter_display_text = if filter_is_placeholder {
            "Filter symbols...".to_string()
        } else {
            state.filter_query().to_string()
        };

        let list_top_y = (filter_rect_px[1] + filter_h + gap).min(metrics.editor_bottom_y_px);
        let max_visible_rows = Self::max_visible_rows_below_y(metrics, top_y_px);
        let visible_rows = state.visible_rows(symbols);
        let total_visible_rows = visible_rows.len();

        let (scroll_offset, end_idx) = if max_visible_rows == 0 || visible_rows.is_empty() {
            (0, 0)
        } else {
            let max_scroll = visible_rows.len().saturating_sub(max_visible_rows);
            let start = state.scroll_offset().min(max_scroll);
            let end = (start + max_visible_rows).min(visible_rows.len());
            (start, end)
        };

        let row_height_px = SIDEBAR_ROW_HEIGHT_LOGICAL * scale;
        let row_pad_x = (SIDEBAR_PAD_X_LOGICAL * scale).round();
        let indent_px = SIDEBAR_INDENT_LOGICAL * scale;
        let toggle_w_px = (OUTLINE_TOGGLE_W_LOGICAL * scale).round();
        let accent_bar_w_px = (2.0 * scale).round().max(2.0).min(sidebar_w);
        let text_v_pad = ((row_height_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;

        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));
        for (vis_idx, row) in visible_rows[scroll_offset..end_idx].iter().enumerate() {
            let visible_index = scroll_offset + vis_idx;
            let ry = list_top_y + vis_idx as f32 * row_height_px;
            let rect_px = [sidebar_x, ry, sidebar_w, row_height_px];
            let indent_x = sidebar_x + row_pad_x + (row.depth.min(8) as f32) * indent_px;

            let toggle_rect_px = if row.has_children {
                Some([indent_x, ry, toggle_w_px, row_height_px])
            } else {
                None
            };
            let prefix = if row.has_children {
                if row.is_collapsed { "▸ " } else { "▾ " }
            } else {
                "  "
            };
            let raw_text = format!("{prefix}[{}] {}", row.kind_tag, row.name);
            let avail_w = ((sidebar_x + sidebar_w - row_pad_x) - indent_x).max(0.0);
            let max_chars = (avail_w / cell_w_px).floor().max(0.0) as usize;
            let display_text = truncate_text(&raw_text, max_chars);

            let is_selected = visible_index == state.selected_index();
            let accent_bar_rect_px = if is_selected && focused {
                Some([sidebar_x, ry, accent_bar_w_px, row_height_px])
            } else {
                None
            };

            let text_origin_px = [indent_x, ry + text_v_pad];
            let bounds_px = rect_bounds(
                indent_x,
                ry,
                (sidebar_x + sidebar_w - row_pad_x).max(indent_x),
                ry + row_height_px,
            );

            rows.push(OutlineRowLayout {
                visible_index,
                symbol_index: row.symbol_index,
                depth: row.depth,
                has_children: row.has_children,
                is_collapsed: row.is_collapsed,
                name: row.name.clone(),
                kind_tag: row.kind_tag.clone(),
                line: row.line,
                utf16_col: row.utf16_col,
                display_text,
                is_selected,
                rect_px,
                toggle_rect_px,
                text_origin_px,
                bounds_px,
                accent_bar_rect_px,
            });
        }

        let list_bounds_px = rect_bounds(
            sidebar_x,
            list_top_y,
            sidebar_x + sidebar_w,
            metrics.editor_bottom_y_px.max(list_top_y),
        );

        Some(Self {
            panel_rect_px: metrics.sidebar_rect_px,
            border_rect_px: metrics.sidebar_border_rect_px,
            filter_rect_px,
            filter_border_rect_px,
            filter_text_origin_px,
            filter_bounds_px,
            filter_display_text,
            filter_is_placeholder,
            list_bounds_px,
            row_height_px,
            max_visible_rows,
            scroll_offset,
            total_visible_rows,
            rows,
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<OutlineHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if rect_contains(self.filter_rect_px, x_px, y_px) {
            return Some(OutlineHitTarget::FilterInput);
        }
        for row in &self.rows {
            if let Some(toggle_rect) = row.toggle_rect_px
                && rect_contains(toggle_rect, x_px, y_px)
            {
                return Some(OutlineHitTarget::ToggleCollapse(row.visible_index));
            }
            if rect_contains(row.rect_px, x_px, y_px) {
                return Some(OutlineHitTarget::SelectRow(row.visible_index));
            }
        }
        None
    }
}

fn truncate_text(text: &str, max_chars: usize) -> String {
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

fn rect_contains(rect: [f32; 4], x_px: f32, y_px: f32) -> bool {
    let [rx, ry, rw, rh] = rect;
    rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
}

fn rect_bounds(left: f32, top: f32, right: f32, bottom: f32) -> [i32; 4] {
    let l = left.round() as i32;
    let t = top.round() as i32;
    let r = (right.round() as i32).max(l);
    let b = (bottom.round() as i32).max(t);
    [l, t, r, b]
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}
