use std::ops::Range;

use lumen_core::editing::find_matching_bracket;
use lumen_core::folding::{FoldState, VisualLineMap};
use lumen_core::{Document, WhitespaceRenderMode};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, PaneRect, TOP_PAD_LOGICAL};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IndentGuideRect {
    pub doc_line: usize,
    pub visual_line: usize,
    pub level: usize,
    pub rect_px: [f32; 4],
    pub is_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhitespaceGlyphKind {
    Space,
    Tab,
}

impl WhitespaceGlyphKind {
    pub const fn glyph(self) -> char {
        match self {
            Self::Space => '·',
            Self::Tab => '→',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WhitespaceGlyphPlacement {
    pub doc_line: usize,
    pub visual_line: usize,
    pub char_pos: usize,
    pub kind: WhitespaceGlyphKind,
    pub origin_px: [f32; 2],
    pub rect_px: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoldIndicatorLayout {
    pub doc_line: usize,
    pub visual_line: usize,
    pub is_collapsed: bool,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub label: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FoldInlinePillLayout {
    pub doc_line: usize,
    pub visual_line: usize,
    pub hidden_lines: usize,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BracketMatchHighlight {
    pub char_pos: usize,
    pub doc_line: usize,
    pub rect_px: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct OverlayViewportParams {
    pub tab_size: usize,
    pub scroll_y_logical: f32,
    pub scroll_x_logical: f32,
    pub line_height_logical: f32,
    pub cell_w_logical: f32,
    pub scale_factor: f32,
}

impl Default for OverlayViewportParams {
    fn default() -> Self {
        Self {
            tab_size: 4,
            scroll_y_logical: 0.0,
            scroll_x_logical: 0.0,
            line_height_logical: LINE_HEIGHT_LOGICAL,
            cell_w_logical: 8.4,
            scale_factor: 1.0,
        }
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.1, 16.0)
    } else {
        1.0
    }
}

fn visual_line_y_px(
    pane: &PaneRect,
    visual_line: usize,
    scroll_y_logical: f32,
    line_height_logical: f32,
    scale: f32,
) -> f32 {
    let top_pad = TOP_PAD_LOGICAL * scale;
    let lh_px = line_height_logical * scale;
    let scroll_px = scroll_y_logical * scale;
    pane.editor_top_y_px + top_pad + visual_line as f32 * lh_px - scroll_px
}

fn visual_col_for_char_in_line(line: &str, char_col: usize, tab_size: usize) -> usize {
    let tab = tab_size.max(1);
    let mut col = 0usize;
    for ch in line.chars().take(char_col) {
        if ch == '\t' {
            col += tab - (col % tab);
        } else {
            col += 1;
        }
    }
    col
}

fn leading_indent_cols(line: &str, tab_size: usize) -> (usize, bool) {
    let tab = tab_size.max(1);
    let mut cols = 0usize;
    let mut is_blank = true;
    for ch in line.chars() {
        if ch == ' ' {
            cols += 1;
        } else if ch == '\t' {
            cols += tab - (cols % tab);
        } else {
            is_blank = false;
            break;
        }
    }
    (cols, is_blank)
}

pub fn compute_indent_guides(
    doc: &Document,
    fold_state: Option<&FoldState>,
    visual_map: Option<&VisualLineMap>,
    visible_visual_lines: Range<usize>,
    pane: &PaneRect,
    params: &OverlayViewportParams,
) -> Vec<IndentGuideRect> {
    let tab = params.tab_size.clamp(1, 16);
    let scale = sanitize_scale(params.scale_factor);
    let lh_px = params.line_height_logical.max(1.0) * scale;
    let cell_w_px = params.cell_w_logical.max(1.0) * scale;
    let scroll_x_px = params.scroll_x_logical * scale;
    let editor_left = pane.editor[0];
    let editor_right = pane.editor[0] + pane.editor[2];
    let guide_w = scale.round().max(1.0);

    let total_doc_lines = doc.len_lines();
    let vis_count = visual_map.map_or(total_doc_lines, |m| m.visual_line_count());
    let start_vis = visible_visual_lines.start.min(vis_count);
    let end_vis = visible_visual_lines.end.min(vis_count);
    if start_vis >= end_vis || pane.editor[2] <= 0.0 || pane.editor[3] <= 0.0 {
        return Vec::new();
    }

    let cursor_line = doc.rope().char_to_line(doc.cursor_char());
    let cursor_line_str = doc.line_str(cursor_line).unwrap_or_default();
    let (cursor_indent_cols, _) = leading_indent_cols(&cursor_line_str, tab);
    let active_level = cursor_indent_cols / tab;

    // Collect doc lines for the visible slice plus immediate context for blank lines.
    let mut guides = Vec::new();
    for vis_line in start_vis..end_vis {
        let doc_line = visual_map
            .and_then(|m| m.visual_to_doc(vis_line))
            .unwrap_or(vis_line);
        if doc_line >= total_doc_lines {
            continue;
        }
        let line_str = doc.line_str(doc_line).unwrap_or_default();
        let (raw_cols, is_blank) = leading_indent_cols(&line_str, tab);
        let indent_cols = if is_blank {
            let prev_cols = (0..doc_line)
                .rev()
                .take(16)
                .find_map(|l| {
                    if fold_state.is_some_and(|fs| fs.is_line_hidden(l)) {
                        return None;
                    }
                    let s = doc.line_str(l)?;
                    let (c, blank) = leading_indent_cols(&s, tab);
                    (!blank).then_some(c)
                })
                .unwrap_or(0);
            let next_cols = ((doc_line + 1)..total_doc_lines)
                .take(16)
                .find_map(|l| {
                    if fold_state.is_some_and(|fs| fs.is_line_hidden(l)) {
                        return None;
                    }
                    let s = doc.line_str(l)?;
                    let (c, blank) = leading_indent_cols(&s, tab);
                    (!blank).then_some(c)
                })
                .unwrap_or(0);
            prev_cols.min(next_cols)
        } else {
            raw_cols
        };

        let levels = indent_cols / tab;
        if levels == 0 {
            continue;
        }

        let y_px = visual_line_y_px(
            pane,
            vis_line,
            params.scroll_y_logical,
            params.line_height_logical,
            scale,
        );
        if y_px + lh_px <= pane.editor_top_y_px || y_px >= pane.editor_bottom_y_px {
            continue;
        }
        let clipped_top = y_px.max(pane.editor_top_y_px);
        let clipped_bottom = (y_px + lh_px).min(pane.editor_bottom_y_px);
        let clipped_h = (clipped_bottom - clipped_top).max(0.0);
        if clipped_h <= 0.0 {
            continue;
        }

        for level in 1..=levels {
            let col = level * tab;
            let x_px = (pane.text_origin_x_px + col as f32 * cell_w_px - scroll_x_px).round();
            if x_px + guide_w <= editor_left || x_px >= editor_right {
                continue;
            }
            guides.push(IndentGuideRect {
                doc_line,
                visual_line: vis_line,
                level,
                rect_px: [x_px, clipped_top, guide_w, clipped_h],
                is_active: level == active_level && active_level > 0,
            });
        }
    }

    guides
}

pub fn compute_whitespace_glyphs(
    doc: &Document,
    mode: WhitespaceRenderMode,
    visual_map: Option<&VisualLineMap>,
    visible_visual_lines: Range<usize>,
    pane: &PaneRect,
    params: &OverlayViewportParams,
) -> Vec<WhitespaceGlyphPlacement> {
    if mode == WhitespaceRenderMode::None || pane.editor[2] <= 0.0 || pane.editor[3] <= 0.0 {
        return Vec::new();
    }
    if mode == WhitespaceRenderMode::Selection && doc.selections().iter().all(|s| s.is_empty()) {
        return Vec::new();
    }

    let tab = params.tab_size.clamp(1, 16);
    let scale = sanitize_scale(params.scale_factor);
    let lh_px = params.line_height_logical.max(1.0) * scale;
    let cell_w_px = params.cell_w_logical.max(1.0) * scale;
    let scroll_x_px = params.scroll_x_logical * scale;
    let editor_left = pane.editor[0];
    let editor_right = pane.editor[0] + pane.editor[2];

    let total_doc_lines = doc.len_lines();
    let vis_count = visual_map.map_or(total_doc_lines, |m| m.visual_line_count());
    let start_vis = visible_visual_lines.start.min(vis_count);
    let end_vis = visible_visual_lines.end.min(vis_count);

    let mut placements = Vec::new();
    for vis_line in start_vis..end_vis {
        let doc_line = visual_map
            .and_then(|m| m.visual_to_doc(vis_line))
            .unwrap_or(vis_line);
        if doc_line >= total_doc_lines {
            continue;
        }
        let y_px = visual_line_y_px(
            pane,
            vis_line,
            params.scroll_y_logical,
            params.line_height_logical,
            scale,
        );
        if y_px + lh_px <= pane.editor_top_y_px || y_px >= pane.editor_bottom_y_px {
            continue;
        }

        let line_start_char = doc.rope().line_to_char(doc_line);
        let line_str = doc.line_str(doc_line).unwrap_or_default();
        let mut visual_col = 0usize;
        for (char_idx_in_line, ch) in line_str.chars().enumerate() {
            let char_pos = line_start_char + char_idx_in_line;
            let (kind, col_advance) = match ch {
                ' ' => (Some(WhitespaceGlyphKind::Space), 1),
                '\t' => (Some(WhitespaceGlyphKind::Tab), tab - (visual_col % tab)),
                _ => (None, 1),
            };
            if let Some(kind) = kind {
                let included = match mode {
                    WhitespaceRenderMode::None => false,
                    WhitespaceRenderMode::All => true,
                    WhitespaceRenderMode::Selection => doc.selections().iter().any(|sel| {
                        let (s, e) = sel.range();
                        char_pos >= s && char_pos < e
                    }),
                };
                if included {
                    let x_px = pane.text_origin_x_px + visual_col as f32 * cell_w_px - scroll_x_px;
                    let w_px = col_advance as f32 * cell_w_px;
                    if x_px + w_px > editor_left && x_px < editor_right {
                        placements.push(WhitespaceGlyphPlacement {
                            doc_line,
                            visual_line: vis_line,
                            char_pos,
                            kind,
                            origin_px: [x_px, y_px],
                            rect_px: [x_px, y_px, w_px, lh_px],
                        });
                    }
                }
            }
            visual_col += col_advance;
        }
    }

    placements
}

pub fn compute_fold_indicators(
    fold_state: &FoldState,
    visual_map: &VisualLineMap,
    visible_visual_lines: Range<usize>,
    pane: &PaneRect,
    params: &OverlayViewportParams,
) -> Vec<FoldIndicatorLayout> {
    if pane.gutter_w_px <= 0.0 || pane.gutter[2] <= 0.0 {
        return Vec::new();
    }
    let scale = sanitize_scale(params.scale_factor);
    let lh_px = params.line_height_logical.max(1.0) * scale;
    let vis_count = visual_map.visual_line_count();
    let start_vis = visible_visual_lines.start.min(vis_count);
    let end_vis = visible_visual_lines.end.min(vis_count);
    if start_vis >= end_vis {
        return Vec::new();
    }

    let ind_w = (16.0 * scale).round().min(pane.gutter[2]);
    let strip_w = pane.diff_strip[2];
    let ind_x = (pane.gutter[0] + pane.gutter[2] - strip_w - ind_w).max(pane.gutter[0]);

    let mut out = Vec::new();
    for range in fold_state.ranges() {
        let Some(vis_line) = visual_map.doc_to_visual(range.start_line) else {
            continue;
        };
        if vis_line < start_vis || vis_line >= end_vis {
            continue;
        }
        let y_px = visual_line_y_px(
            pane,
            vis_line,
            params.scroll_y_logical,
            params.line_height_logical,
            scale,
        );
        if y_px + lh_px <= pane.editor_top_y_px || y_px >= pane.editor_bottom_y_px {
            continue;
        }
        let is_collapsed = fold_state.is_collapsed(range.start_line);
        out.push(FoldIndicatorLayout {
            doc_line: range.start_line,
            visual_line: vis_line,
            is_collapsed,
            rect_px: [ind_x, y_px, ind_w, lh_px],
            text_origin_px: [ind_x + (1.0 * scale).round(), y_px],
            label: if is_collapsed { "[>]" } else { "[v]" },
        });
    }
    out
}

pub fn hit_test_fold_gutter(
    indicators: &[FoldIndicatorLayout],
    x_px: f32,
    y_px: f32,
) -> Option<usize> {
    if !x_px.is_finite() || !y_px.is_finite() {
        return None;
    }
    for ind in indicators {
        let [rx, ry, rw, rh] = ind.rect_px;
        if rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh {
            return Some(ind.doc_line);
        }
    }
    None
}

pub fn compute_fold_inline_pills(
    doc: &Document,
    fold_state: &FoldState,
    visual_map: &VisualLineMap,
    visible_visual_lines: Range<usize>,
    pane: &PaneRect,
    params: &OverlayViewportParams,
) -> Vec<FoldInlinePillLayout> {
    let tab = params.tab_size.clamp(1, 16);
    let scale = sanitize_scale(params.scale_factor);
    let lh_px = params.line_height_logical.max(1.0) * scale;
    let cell_w_px = params.cell_w_logical.max(1.0) * scale;
    let scroll_x_px = params.scroll_x_logical * scale;
    let editor_left = pane.editor[0];
    let editor_right = pane.editor[0] + pane.editor[2];

    let vis_count = visual_map.visual_line_count();
    let start_vis = visible_visual_lines.start.min(vis_count);
    let end_vis = visible_visual_lines.end.min(vis_count);
    if start_vis >= end_vis || pane.editor[2] <= 0.0 {
        return Vec::new();
    }

    let mut pills = Vec::new();
    for range in fold_state.ranges() {
        if !fold_state.is_collapsed(range.start_line) {
            continue;
        }
        let Some(vis_line) = visual_map.doc_to_visual(range.start_line) else {
            continue;
        };
        if vis_line < start_vis || vis_line >= end_vis {
            continue;
        }
        let y_px = visual_line_y_px(
            pane,
            vis_line,
            params.scroll_y_logical,
            params.line_height_logical,
            scale,
        );
        if y_px + lh_px <= pane.editor_top_y_px || y_px >= pane.editor_bottom_y_px {
            continue;
        }

        let line_str = doc.line_str(range.start_line).unwrap_or_default();
        let line_vis_cols = visual_col_for_char_in_line(&line_str, line_str.chars().count(), tab);
        let pill_x = pane.text_origin_x_px + (line_vis_cols as f32 + 1.0) * cell_w_px - scroll_x_px;
        let label = " ... ".to_string();
        let pill_w = label.chars().count() as f32 * cell_w_px;
        if pill_x + pill_w <= editor_left || pill_x >= editor_right {
            continue;
        }
        pills.push(FoldInlinePillLayout {
            doc_line: range.start_line,
            visual_line: vis_line,
            hidden_lines: range.hidden_line_count(),
            rect_px: [
                pill_x,
                y_px + (2.0 * scale).round(),
                pill_w,
                (lh_px - 4.0 * scale).max(2.0),
            ],
            text_origin_px: [pill_x, y_px],
            label,
        });
    }
    pills
}

pub fn compute_bracket_match_highlights(
    doc: &Document,
    visual_map: Option<&VisualLineMap>,
    pane: &PaneRect,
    params: &OverlayViewportParams,
) -> Vec<BracketMatchHighlight> {
    let Some((src_pos, dst_pos)) = find_matching_bracket(doc, doc.cursor_char()) else {
        return Vec::new();
    };
    if pane.editor[2] <= 0.0 || pane.editor[3] <= 0.0 {
        return Vec::new();
    }

    let tab = params.tab_size.clamp(1, 16);
    let scale = sanitize_scale(params.scale_factor);
    let lh_px = params.line_height_logical.max(1.0) * scale;
    let cell_w_px = params.cell_w_logical.max(1.0) * scale;
    let scroll_x_px = params.scroll_x_logical * scale;
    let editor_left = pane.editor[0];
    let editor_right = pane.editor[0] + pane.editor[2];

    let mut out = Vec::with_capacity(2);
    for char_pos in [src_pos, dst_pos] {
        let doc_line = doc.rope().char_to_line(char_pos);
        let vis_line = match visual_map {
            Some(map) => match map.doc_to_visual(doc_line) {
                Some(v) => v,
                None => continue,
            },
            None => doc_line,
        };
        let y_px = visual_line_y_px(
            pane,
            vis_line,
            params.scroll_y_logical,
            params.line_height_logical,
            scale,
        );
        if y_px + lh_px <= pane.editor_top_y_px || y_px >= pane.editor_bottom_y_px {
            continue;
        }
        let line_start = doc.rope().line_to_char(doc_line);
        let line_str = doc.line_str(doc_line).unwrap_or_default();
        let vis_col = visual_col_for_char_in_line(&line_str, char_pos - line_start, tab);
        let x_px = pane.text_origin_x_px + vis_col as f32 * cell_w_px - scroll_x_px;
        if x_px + cell_w_px <= editor_left || x_px >= editor_right {
            continue;
        }
        let clipped_top = y_px.max(pane.editor_top_y_px);
        let clipped_bottom = (y_px + lh_px).min(pane.editor_bottom_y_px);
        let clipped_h = (clipped_bottom - clipped_top).max(0.0);
        if clipped_h <= 0.0 {
            continue;
        }
        out.push(BracketMatchHighlight {
            char_pos,
            doc_line,
            rect_px: [x_px, clipped_top, cell_w_px, clipped_h],
        });
    }

    out
}
