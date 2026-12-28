use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use lumen_core::folding::VisualLineMap;
use lumen_core::semantic_tokens::{
    InlayHintItem, InlayHintKind, SemanticTokenSpan, merge_semantic_tokens_for_line,
};
use lumen_core::{
    DEFAULT_SPLIT_RATIO, Document, HighlightKind, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, SplitAxis,
    SyntaxHighlighter,
};

pub const SCROLL_BUFFER_LINES: usize = 8;
pub const FONT_SIZE_LOGICAL: f32 = 14.0;
pub const LINE_HEIGHT_LOGICAL: f32 = 20.0;
pub const TOP_PAD_LOGICAL: f32 = 8.0;
pub const BOTTOM_PAD_LOGICAL: f32 = 8.0;
pub const GUTTER_PAD_X_LOGICAL: f32 = 12.0;
pub const TEXT_PAD_X_LOGICAL: f32 = 12.0;
pub const TAB_BAR_HEIGHT_LOGICAL: f32 = 28.0;
pub const STATUS_BAR_HEIGHT_LOGICAL: f32 = 26.0;
pub const STATUS_TEXT_PAD_X_LOGICAL: f32 = 12.0;
pub const MONO_CELL_WIDTH_LOGICAL: f32 = 8.4;
pub const GUTTER_DIFF_STRIP_W_LOGICAL: f32 = 4.0;
pub const GUTTER_DIFF_BAR_W_LOGICAL: f32 = 3.0;
pub const GUTTER_DIFF_DELETE_TICK_W_LOGICAL: f32 = 6.0;
pub const GUTTER_DIFF_DELETE_TICK_H_LOGICAL: f32 = 2.0;
pub const TERMINAL_DEFAULT_HEIGHT_LOGICAL: f32 = 220.0;
pub const TERMINAL_MIN_HEIGHT_LOGICAL: f32 = 100.0;
pub const TERMINAL_MAX_HEIGHT_RATIO: f32 = 0.55;
pub const TERMINAL_HEADER_HEIGHT_LOGICAL: f32 = 24.0;
pub const TERMINAL_RESIZE_HANDLE_LOGICAL: f32 = 4.0;
pub const EDITOR_SCROLLBAR_WIDTH_LOGICAL: f32 = 8.0;
pub const EDITOR_SCROLLBAR_MARGIN_LOGICAL: f32 = 2.0;
pub const EDITOR_SCROLLBAR_MIN_THUMB_LOGICAL: f32 = 28.0;
pub const EDITOR_HSCROLLBAR_HEIGHT_LOGICAL: f32 = 8.0;
pub const EDITOR_HSCROLLBAR_MARGIN_LOGICAL: f32 = 2.0;
pub const EDITOR_HSCROLLBAR_MIN_THUMB_LOGICAL: f32 = 28.0;
pub const ZEN_MAX_WIDTH_LOGICAL: f32 = 880.0;
pub const ZEN_MIN_WIDTH_LOGICAL: f32 = 320.0;
const MAX_LINE_SCAN_FOR_HSCROLL: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorHScrollbarLayout {
    pub track_rect_px: [f32; 4],
    pub thumb_rect_px: [f32; 4],
    pub hit_rect_px: [f32; 4],
    pub scroll_x_logical: f32,
    pub max_scroll_x_logical: f32,
}

impl EditorHScrollbarLayout {
    pub fn track_rect(editor_rect_px: [f32; 4], scale_factor: f32) -> Option<[f32; 4]> {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        let [ex, ey, ew, eh] = editor_rect_px;
        if !ex.is_finite() || !ey.is_finite() || !ew.is_finite() || !eh.is_finite() {
            return None;
        }
        let margin_px = (EDITOR_HSCROLLBAR_MARGIN_LOGICAL * scale).round();
        let v_reserve_px =
            ((EDITOR_SCROLLBAR_WIDTH_LOGICAL + 2.0 * EDITOR_SCROLLBAR_MARGIN_LOGICAL) * scale)
                .round();
        let track_h_px = (EDITOR_HSCROLLBAR_HEIGHT_LOGICAL * scale).round().max(6.0);
        let track_w_px = (ew - v_reserve_px - 2.0 * margin_px).max(0.0);
        if eh < track_h_px + 2.0 * margin_px || track_w_px < 12.0 {
            return None;
        }

        let track_x_px = ex + margin_px;
        let track_y_px = ey + eh - track_h_px - margin_px;
        Some([track_x_px, track_y_px, track_w_px, track_h_px])
    }

    pub fn compute(
        editor_rect_px: [f32; 4],
        scroll_x_logical: f32,
        max_scroll_x_logical: f32,
        scale_factor: f32,
    ) -> Option<Self> {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        if !max_scroll_x_logical.is_finite() || max_scroll_x_logical <= f32::EPSILON {
            return None;
        }
        let [_ex, ey, _ew, eh] = editor_rect_px;
        let [track_x_px, track_y_px, track_w_px, track_h_px] =
            Self::track_rect(editor_rect_px, scale)?;
        let viewport_w_logical = track_w_px / scale;
        if !viewport_w_logical.is_finite() || viewport_w_logical <= 0.0 {
            return None;
        }
        let hit_pad_px = (4.0 * scale).round();
        let hit_y_px = (track_y_px - hit_pad_px).max(ey);
        let hit_h_px = (ey + eh - hit_y_px).max(0.0);

        let content_w_logical = viewport_w_logical + max_scroll_x_logical;
        let min_thumb_w_px = (EDITOR_HSCROLLBAR_MIN_THUMB_LOGICAL * scale)
            .round()
            .min(track_w_px);
        let raw_thumb_w_px = (viewport_w_logical / content_w_logical) * track_w_px;
        let thumb_w_px = raw_thumb_w_px.clamp(min_thumb_w_px, track_w_px);
        let max_travel_px = (track_w_px - thumb_w_px).max(0.0);

        let clamped_scroll = if scroll_x_logical.is_finite() {
            scroll_x_logical.clamp(0.0, max_scroll_x_logical)
        } else {
            0.0
        };
        let left_ratio = (clamped_scroll / max_scroll_x_logical).clamp(0.0, 1.0);
        let thumb_x_px = track_x_px + left_ratio * max_travel_px;

        Some(Self {
            track_rect_px: [track_x_px, track_y_px, track_w_px, track_h_px],
            thumb_rect_px: [thumb_x_px, track_y_px, thumb_w_px, track_h_px],
            hit_rect_px: [track_x_px, hit_y_px, track_w_px, hit_h_px],
            scroll_x_logical: clamped_scroll,
            max_scroll_x_logical,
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
        let [_, hy, _, hh] = self.hit_rect_px;
        let [tx, _, tw, _] = self.thumb_rect_px;
        x_px >= tx && x_px < tx + tw && y_px >= hy && y_px < hy + hh
    }

    pub fn scroll_x_for_thumb_left(&self, thumb_left_x_px: f32) -> f32 {
        if !thumb_left_x_px.is_finite() || self.max_scroll_x_logical <= f32::EPSILON {
            return 0.0;
        }
        let max_travel_px = (self.track_rect_px[2] - self.thumb_rect_px[2]).max(0.0);
        if max_travel_px <= f32::EPSILON {
            return 0.0;
        }
        let left_ratio =
            ((thumb_left_x_px - self.track_rect_px[0]) / max_travel_px).clamp(0.0, 1.0);
        (left_ratio * self.max_scroll_x_logical).clamp(0.0, self.max_scroll_x_logical)
    }

    pub fn scroll_x_for_click(&self, x_px: f32) -> f32 {
        self.scroll_x_for_thumb_left(x_px - self.thumb_rect_px[2] * 0.5)
    }
}

pub fn max_scroll_x_logical_for_pane(
    doc: &Document,
    pane: &PaneRect,
    scale_factor: f32,
    cell_w_logical: f32,
    word_wrap: bool,
) -> f32 {
    if word_wrap {
        return 0.0;
    }
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(0.1, 16.0)
    } else {
        1.0
    };
    let pane_right_x = pane.editor[0] + pane.editor[2];
    let v_reserve_px =
        ((EDITOR_SCROLLBAR_WIDTH_LOGICAL + 2.0 * EDITOR_SCROLLBAR_MARGIN_LOGICAL) * scale).round();
    let viewport_w_logical =
        ((pane_right_x - pane.text_origin_x_px - v_reserve_px).max(0.0)) / scale;
    if viewport_w_logical <= 0.0 {
        return 0.0;
    }
    let line_count = doc.len_lines().min(MAX_LINE_SCAN_FOR_HSCROLL);
    let mut max_chars = 0usize;
    for line_idx in 0..line_count {
        let len = doc.line_len_chars(line_idx);
        if len > max_chars {
            max_chars = len;
        }
    }
    let content_w_logical = max_chars as f32 * cell_w_logical + TEXT_PAD_X_LOGICAL * 2.0;
    (content_w_logical - viewport_w_logical).max(0.0)
}

pub fn editor_text_clip_bounds_px(
    editor_rect_px: [f32; 4],
    has_hscrollbar: bool,
    scale_factor: f32,
) -> [i32; 4] {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(0.1, 16.0)
    } else {
        1.0
    };
    let [ex, ey, ew, eh] = editor_rect_px;
    let left = ex.round() as i32;
    let top = ey.round() as i32;
    let right_raw =
        if let Some(track_rect) = EditorScrollbarLayout::track_rect(editor_rect_px, scale) {
            (track_rect[0] - (2.0 * scale).round()).max(ex)
        } else {
            ex + ew
        };
    let bottom_raw = if has_hscrollbar
        && let Some(h_track) = EditorHScrollbarLayout::track_rect(editor_rect_px, scale)
    {
        (h_track[1] - (2.0 * scale).round()).max(ey)
    } else {
        ey + eh
    };
    let right = (right_raw.round() as i32).max(left);
    let bottom = (bottom_raw.round() as i32).max(top);
    [left, top, right, bottom]
}

pub const DRAG_AUTOSCROLL_INTERVAL_MS: u64 = 16;

/// Computes the `(dx_logical, dy_logical)` auto-scroll step for one tick while
/// dragging a selection at `(x_px, y_px)` relative to `editor_rect_px`.
/// Returns `(0.0, 0.0)` when the cursor is inside the pane bounds.
pub fn compute_drag_auto_scroll_delta(
    editor_rect_px: [f32; 4],
    x_px: f32,
    y_px: f32,
    scale_factor: f32,
    line_height_logical: f32,
) -> (f32, f32) {
    let [ex, ey, ew, eh] = editor_rect_px;
    if !ex.is_finite()
        || !ey.is_finite()
        || !ew.is_finite()
        || !eh.is_finite()
        || !x_px.is_finite()
        || !y_px.is_finite()
        || ew <= 0.0
        || eh <= 0.0
    {
        return (0.0, 0.0);
    }
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(0.1, 16.0)
    } else {
        1.0
    };
    let lh = if line_height_logical.is_finite() && line_height_logical > 0.0 {
        line_height_logical
    } else {
        LINE_HEIGHT_LOGICAL
    };
    let right = ex + ew;
    let bottom = ey + eh;

    let dy = if y_px < ey {
        let dist = (ey - y_px) / scale;
        -lh * (0.35 + (dist / 60.0).min(2.65))
    } else if y_px > bottom {
        let dist = (y_px - bottom) / scale;
        lh * (0.35 + (dist / 60.0).min(2.65))
    } else {
        0.0
    };

    let dx = if x_px < ex {
        let dist = (ex - x_px) / scale;
        -(14.0 + (dist / 3.0).min(48.0))
    } else if x_px > right {
        let dist = (x_px - right) / scale;
        14.0 + (dist / 3.0).min(48.0)
    } else {
        0.0
    };

    (dx, dy)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorScrollbarLayout {
    pub track_rect_px: [f32; 4],
    pub thumb_rect_px: [f32; 4],
    pub hit_rect_px: [f32; 4],
    pub scroll_y_logical: f32,
    pub max_scroll_logical: f32,
}

impl EditorScrollbarLayout {
    pub fn track_rect(editor_rect_px: [f32; 4], scale_factor: f32) -> Option<[f32; 4]> {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        let [ex, ey, ew, eh] = editor_rect_px;
        if !ex.is_finite() || !ey.is_finite() || !ew.is_finite() || !eh.is_finite() {
            return None;
        }
        let margin_px = (EDITOR_SCROLLBAR_MARGIN_LOGICAL * scale).round();
        let track_w_px = (EDITOR_SCROLLBAR_WIDTH_LOGICAL * scale).round().max(6.0);
        let track_h_px = (eh - 2.0 * margin_px).max(0.0);
        if ew < track_w_px + 2.0 * margin_px || track_h_px < 4.0 {
            return None;
        }

        let track_x_px = ex + ew - track_w_px - margin_px;
        let track_y_px = ey + margin_px;
        Some([track_x_px, track_y_px, track_w_px, track_h_px])
    }

    pub fn compute(
        editor_rect_px: [f32; 4],
        scroll_y_logical: f32,
        max_scroll_logical: f32,
        scale_factor: f32,
    ) -> Option<Self> {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        if !max_scroll_logical.is_finite() || max_scroll_logical <= f32::EPSILON {
            return None;
        }
        let [ex, ey, ew, eh] = editor_rect_px;
        let editor_h_logical = eh / scale;
        if !editor_h_logical.is_finite() || editor_h_logical <= 0.0 {
            return None;
        }
        let [track_x_px, track_y_px, track_w_px, track_h_px] =
            Self::track_rect(editor_rect_px, scale)?;
        let hit_pad_px = (4.0 * scale).round();
        let hit_x_px = (track_x_px - hit_pad_px).max(ex);
        let hit_w_px = (ex + ew - hit_x_px).max(0.0);

        let content_h_logical = editor_h_logical + max_scroll_logical;
        let min_thumb_h_px = (EDITOR_SCROLLBAR_MIN_THUMB_LOGICAL * scale)
            .round()
            .min(track_h_px);
        let raw_thumb_h_px = (editor_h_logical / content_h_logical) * track_h_px;
        let thumb_h_px = raw_thumb_h_px.clamp(min_thumb_h_px, track_h_px);
        let max_travel_px = (track_h_px - thumb_h_px).max(0.0);

        let clamped_scroll = if scroll_y_logical.is_finite() {
            scroll_y_logical.clamp(0.0, max_scroll_logical)
        } else {
            0.0
        };
        let top_ratio = (clamped_scroll / max_scroll_logical).clamp(0.0, 1.0);
        let thumb_y_px = track_y_px + top_ratio * max_travel_px;

        Some(Self {
            track_rect_px: [track_x_px, track_y_px, track_w_px, track_h_px],
            thumb_rect_px: [track_x_px, thumb_y_px, track_w_px, thumb_h_px],
            hit_rect_px: [hit_x_px, ey, hit_w_px, eh],
            scroll_y_logical: clamped_scroll,
            max_scroll_logical,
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

    pub fn scroll_y_for_thumb_top(&self, thumb_top_y_px: f32) -> f32 {
        if !thumb_top_y_px.is_finite() || self.max_scroll_logical <= f32::EPSILON {
            return 0.0;
        }
        let max_travel_px = (self.track_rect_px[3] - self.thumb_rect_px[3]).max(0.0);
        if max_travel_px <= f32::EPSILON {
            return 0.0;
        }
        let top_ratio = ((thumb_top_y_px - self.track_rect_px[1]) / max_travel_px).clamp(0.0, 1.0);
        (top_ratio * self.max_scroll_logical).clamp(0.0, self.max_scroll_logical)
    }

    pub fn scroll_y_for_click(&self, y_px: f32) -> f32 {
        self.scroll_y_for_thumb_top(y_px - self.thumb_rect_px[3] * 0.5)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusTarget {
    #[default]
    Editor,
    SidebarFiles,
    SidebarProjects,
    SidebarOutline,
    SidebarSourceControl,
    ProjectSearchInput,
    ProjectSearchResults,
    Search,
    Palette,
    Terminal,
    WorkspaceTerminal,
    ProblemsPanel,
    Settings,
    DiffView,
    PeekWidget,
    HierarchyPopup,
    PaneChooser,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChooserLayout {
    pub pane_rect_px: [f32; 4],
    pub card_rect_px: [f32; 4],
    pub title_rect_px: [f32; 4],
    pub options: [[f32; 4]; 2],
    pub hint_rect_px: [f32; 4],
}

impl ChooserLayout {
    pub fn compute(pane_rect_px: [f32; 4], scale_factor: f32) -> Self {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let [px, py, pw, ph] = pane_rect_px;
        let pw = pw.max(0.0);
        let ph = ph.max(0.0);

        let max_card_w = (pw - 24.0 * scale).max(0.0);
        let max_card_h = (ph - 24.0 * scale).max(0.0);
        let card_w = (440.0 * scale).min(max_card_w);
        let card_h = (188.0 * scale).min(max_card_h);
        let card_x = px + ((pw - card_w) * 0.5).max(0.0);
        let card_y = py + ((ph - card_h) * 0.5).max(0.0);

        let pad_x = (16.0 * scale).min(card_w * 0.1);
        let pad_y = (14.0 * scale).min(card_h * 0.1);
        let inner_x = card_x + pad_x;
        let inner_w = (card_w - 2.0 * pad_x).max(0.0);

        let title_h = (22.0 * scale).min(card_h * 0.2);
        let hint_h = (18.0 * scale).min(card_h * 0.16);
        let gap = (8.0 * scale).min(card_h * 0.06);

        let title_rect_px = [inner_x, card_y + pad_y, inner_w, title_h];
        let options_top = title_rect_px[1] + title_h + gap;
        let hint_y = (card_y + card_h - pad_y - hint_h).max(options_top);
        let hint_rect_px = [
            inner_x,
            hint_y,
            inner_w,
            (card_y + card_h - pad_y - hint_y).max(0.0),
        ];

        let avail_opt_h = (hint_y - options_top - gap * 2.0).max(0.0);
        let opt_h = (avail_opt_h * 0.5).max(0.0);
        let opt0_rect = [inner_x, options_top, inner_w, opt_h];
        let opt1_rect = [inner_x, options_top + opt_h + gap, inner_w, opt_h];

        Self {
            pane_rect_px: [px, py, pw, ph],
            card_rect_px: [card_x, card_y, card_w, card_h],
            title_rect_px,
            options: [opt0_rect, opt1_rect],
            hint_rect_px,
        }
    }

    pub fn hit_test_option(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for (idx, &rect) in self.options.iter().enumerate() {
            if rect_contains(rect, x_px, y_px) {
                return Some(idx);
            }
        }
        None
    }
}

pub const SIDEBAR_DEFAULT_WIDTH_LOGICAL: f32 = 240.0;
pub const SIDEBAR_MIN_WIDTH_LOGICAL: f32 = 192.0;
pub const SIDEBAR_MAX_WIDTH_LOGICAL: f32 = 480.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneRect {
    pub pane_rect_px: [f32; 4],
    pub tab_bar: [f32; 4],
    pub tab_bar_border: [f32; 4],
    pub gutter: [f32; 4],
    pub diff_strip: [f32; 4],
    pub gutter_border: [f32; 4],
    pub editor: [f32; 4],
    pub status_hint: [f32; 4],
    pub text_origin_x_px: f32,
    pub editor_top_y_px: f32,
    pub editor_bottom_y_px: f32,
    pub gutter_w_px: f32,
}

impl PaneRect {
    pub const fn zero() -> Self {
        Self {
            pane_rect_px: [0.0; 4],
            tab_bar: [0.0; 4],
            tab_bar_border: [0.0; 4],
            gutter: [0.0; 4],
            diff_strip: [0.0; 4],
            gutter_border: [0.0; 4],
            editor: [0.0; 4],
            status_hint: [0.0; 4],
            text_origin_x_px: 0.0,
            editor_top_y_px: 0.0,
            editor_bottom_y_px: 0.0,
            gutter_w_px: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitDividerMetrics {
    pub axis: SplitAxis,
    pub line_rect_px: [f32; 4],
    pub hit_rect_px: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub screen_w_px: f32,
    pub screen_h_px: f32,
    pub scale_factor: f32,
    pub tab_bar_h_px: f32,
    pub editor_top_y_px: f32,
    pub gutter_w_px: f32,
    pub text_origin_x_px: f32,
    pub editor_bottom_y_px: f32,
    pub panes_bottom_y_px: f32,
    pub status_h_px: f32,

    pub sidebar_visible: bool,
    pub show_line_numbers: bool,
    pub show_status_bar: bool,
    pub terminal_visible: bool,
    pub sidebar_w_px: f32,
    pub sidebar_rect_px: [f32; 4],
    pub sidebar_border_rect_px: [f32; 4],
    pub sidebar_resize_handle_rect_px: [f32; 4],
    pub tab_bar_rect_px: [f32; 4],
    pub gutter_rect_px: [f32; 4],
    pub gutter_border_rect_px: [f32; 4],
    pub editor_canvas_rect_px: [f32; 4],
    pub status_bar_rect_px: [f32; 4],
    pub terminal_rect_px: [f32; 4],
    pub terminal_border_rect_px: [f32; 4],
    pub terminal_header_rect_px: [f32; 4],
    pub terminal_body_rect_px: [f32; 4],
    pub terminal_resize_handle_rect_px: [f32; 4],

    pub pane_count: usize,
    pub panes: [PaneRect; 2],
    pub split_divider: Option<SplitDividerMetrics>,
    pub active_pane_index: usize,
    pub sidebar_top_filler_rect_px: [f32; 4],
}

impl LayoutMetrics {
    pub fn contains_sidebar(&self, x_px: f32, y_px: f32) -> bool {
        self.sidebar_visible
            && self.sidebar_w_px > 0.0
            && rect_contains(self.sidebar_rect_px, x_px, y_px)
    }

    pub fn contains_sidebar_resize_handle(&self, x_px: f32, y_px: f32) -> bool {
        self.sidebar_visible
            && self.sidebar_w_px > 0.0
            && rect_contains(self.sidebar_resize_handle_rect_px, x_px, y_px)
    }

    pub fn contains_editor_area(&self, x_px: f32, y_px: f32) -> bool {
        if !x_px.is_finite() || !y_px.is_finite() {
            return false;
        }
        if self.pane_count > 1 {
            return !self.contains_split_divider(x_px, y_px)
                && (0..self.pane_count.min(2))
                    .any(|idx| self.pane_editor_contains(idx, x_px, y_px));
        }
        let editor_left_x_px = self.gutter_rect_px[0];
        x_px >= editor_left_x_px
            && x_px < self.screen_w_px
            && y_px >= self.editor_top_y_px
            && y_px < self.panes[0].editor_bottom_y_px
    }

    pub fn contains_terminal(&self, x_px: f32, y_px: f32) -> bool {
        self.terminal_visible && rect_contains(self.terminal_rect_px, x_px, y_px)
    }

    pub fn contains_terminal_body(&self, x_px: f32, y_px: f32) -> bool {
        self.terminal_visible && rect_contains(self.terminal_body_rect_px, x_px, y_px)
    }

    pub fn contains_terminal_resize_handle(&self, x_px: f32, y_px: f32) -> bool {
        self.terminal_visible && rect_contains(self.terminal_resize_handle_rect_px, x_px, y_px)
    }

    pub fn terminal_height_from_cursor(&self, y_px: f32) -> Option<f32> {
        if !y_px.is_finite() || !self.scale_factor.is_finite() || self.scale_factor <= 0.0 {
            return None;
        }
        let screen_h_logical = self.screen_h_px / self.scale_factor;
        let max_logical =
            (screen_h_logical * TERMINAL_MAX_HEIGHT_RATIO).max(TERMINAL_MIN_HEIGHT_LOGICAL);
        let raw_logical = (self.editor_bottom_y_px - y_px) / self.scale_factor;
        Some(raw_logical.clamp(TERMINAL_MIN_HEIGHT_LOGICAL, max_logical))
    }

    pub fn contains_split_divider(&self, x_px: f32, y_px: f32) -> bool {
        self.split_divider
            .is_some_and(|divider| rect_contains(divider.hit_rect_px, x_px, y_px))
    }

    pub fn pane_at(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        (0..self.pane_count.min(2))
            .find(|&idx| rect_contains(self.panes[idx].pane_rect_px, x_px, y_px))
    }

    pub fn pane_editor_contains(&self, pane_idx: usize, x_px: f32, y_px: f32) -> bool {
        if pane_idx >= self.pane_count.min(2) || !x_px.is_finite() || !y_px.is_finite() {
            return false;
        }
        let pane = &self.panes[pane_idx];
        rect_contains(pane.pane_rect_px, x_px, y_px)
            && y_px >= pane.editor_top_y_px
            && y_px < pane.editor_bottom_y_px
    }

    pub fn split_ratio_from_cursor(&self, x_px: f32, y_px: f32) -> Option<f32> {
        let divider = self.split_divider?;
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let editor_left_x_px = if self.sidebar_visible && self.sidebar_w_px > 0.0 {
            self.sidebar_w_px + 1.0
        } else {
            0.0
        };
        let raw = match divider.axis {
            SplitAxis::Vertical => {
                let avail_w = self.screen_w_px - editor_left_x_px;
                if avail_w <= 0.0 {
                    return None;
                }
                (x_px - editor_left_x_px) / avail_w
            }
            SplitAxis::Horizontal => {
                let avail_h = self.panes_bottom_y_px;
                if avail_h <= 0.0 {
                    return None;
                }
                y_px / avail_h
            }
        };
        Some(raw.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO))
    }
}

fn rect_contains(rect: [f32; 4], x_px: f32, y_px: f32) -> bool {
    if !x_px.is_finite() || !y_px.is_finite() {
        return false;
    }
    let [rx, ry, rw, rh] = rect;
    rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
}

#[derive(Debug, Clone)]
pub struct EditorView {
    viewport_width_px: u32,
    viewport_height_px: u32,
    scale_factor: f64,
    scroll_y_logical: f32,
    font_size_logical: f32,
    line_height_logical: f32,
    sidebar_visible: bool,
    sidebar_width_logical: f32,
    show_line_numbers: bool,
    word_wrap: bool,
    show_status_bar: bool,
    terminal_visible: bool,
    terminal_height_logical: f32,
    zen_mode: bool,
    zen_max_width_logical: f32,
}

impl Default for EditorView {
    fn default() -> Self {
        Self::new(1280, 720, 1.0)
    }
}

impl EditorView {
    pub fn new(width_px: u32, height_px: u32, scale_factor: f64) -> Self {
        Self {
            viewport_width_px: width_px,
            viewport_height_px: height_px,
            scale_factor: sanitize_scale(scale_factor),
            scroll_y_logical: 0.0,
            font_size_logical: FONT_SIZE_LOGICAL,
            line_height_logical: LINE_HEIGHT_LOGICAL,
            sidebar_visible: false,
            sidebar_width_logical: SIDEBAR_DEFAULT_WIDTH_LOGICAL,
            show_line_numbers: true,
            word_wrap: false,
            show_status_bar: true,
            terminal_visible: false,
            terminal_height_logical: TERMINAL_DEFAULT_HEIGHT_LOGICAL,
            zen_mode: false,
            zen_max_width_logical: ZEN_MAX_WIDTH_LOGICAL,
        }
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32, scale_factor: f64, total_lines: usize) {
        self.viewport_width_px = width_px;
        self.viewport_height_px = height_px;
        self.scale_factor = sanitize_scale(scale_factor);
        self.clamp_scroll(total_lines);
    }

    pub fn set_scale_factor(&mut self, scale_factor: f64, total_lines: usize) {
        self.scale_factor = sanitize_scale(scale_factor);
        self.clamp_scroll(total_lines);
    }

    pub fn viewport_size_px(&self) -> (u32, u32) {
        (self.viewport_width_px, self.viewport_height_px)
    }

    pub fn scale_factor_f32(&self) -> f32 {
        self.scale_factor as f32
    }

    pub fn scroll_y_logical(&self) -> f32 {
        self.scroll_y_logical
    }

    pub fn font_size_logical(&self) -> f32 {
        self.font_size_logical
    }

    pub fn line_height_logical(&self) -> f32 {
        self.line_height_logical
    }

    pub fn mono_cell_width_logical(&self) -> f32 {
        self.font_size_logical * (MONO_CELL_WIDTH_LOGICAL / FONT_SIZE_LOGICAL)
    }

    pub fn sidebar_visible(&self) -> bool {
        self.sidebar_visible
    }

    pub fn sidebar_width_logical(&self) -> f32 {
        self.sidebar_width_logical
    }

    pub fn show_line_numbers(&self) -> bool {
        self.show_line_numbers
    }

    pub fn word_wrap(&self) -> bool {
        self.word_wrap
    }

    pub fn show_status_bar(&self) -> bool {
        self.show_status_bar
    }

    pub fn set_sidebar(&mut self, visible: bool, width_logical: f32) {
        self.sidebar_visible = visible;
        self.sidebar_width_logical = if width_logical.is_finite() {
            width_logical.clamp(SIDEBAR_MIN_WIDTH_LOGICAL, SIDEBAR_MAX_WIDTH_LOGICAL)
        } else {
            SIDEBAR_DEFAULT_WIDTH_LOGICAL
        };
    }

    pub fn set_show_line_numbers(&mut self, show: bool) {
        self.show_line_numbers = show;
    }

    pub fn set_word_wrap(&mut self, wrap: bool) {
        self.word_wrap = wrap;
    }

    pub fn set_show_status_bar(&mut self, show: bool, total_lines: usize) {
        self.show_status_bar = show;
        self.clamp_scroll(total_lines);
    }

    pub fn terminal_visible(&self) -> bool {
        self.terminal_visible
    }

    pub fn terminal_height_logical(&self) -> f32 {
        self.terminal_height_logical
    }

    pub fn zen_mode(&self) -> bool {
        self.zen_mode
    }

    pub fn set_zen_mode(&mut self, enabled: bool, total_lines: usize) {
        self.zen_mode = enabled;
        self.clamp_scroll(total_lines);
    }

    pub fn toggle_zen_mode(&mut self, total_lines: usize) -> bool {
        self.zen_mode = !self.zen_mode;
        self.clamp_scroll(total_lines);
        self.zen_mode
    }

    pub fn zen_max_width_logical(&self) -> f32 {
        self.zen_max_width_logical
    }

    pub fn set_zen_max_width_logical(&mut self, width_logical: f32) {
        self.zen_max_width_logical = if width_logical.is_finite() && width_logical > 0.0 {
            width_logical.clamp(ZEN_MIN_WIDTH_LOGICAL, 2400.0)
        } else {
            ZEN_MAX_WIDTH_LOGICAL
        };
    }

    pub fn set_terminal(&mut self, visible: bool, height_logical: f32) {
        self.terminal_visible = visible;
        self.terminal_height_logical = if !height_logical.is_finite() || height_logical <= 0.0 {
            TERMINAL_DEFAULT_HEIGHT_LOGICAL
        } else {
            height_logical.clamp(TERMINAL_MIN_HEIGHT_LOGICAL, 800.0)
        };
    }

    pub fn set_font_metrics(&mut self, font_size: f32, line_height: f32, total_lines: usize) {
        self.font_size_logical = if !font_size.is_finite() || font_size <= 0.0 {
            18.0
        } else {
            font_size.clamp(8.0, 48.0)
        };
        self.line_height_logical = if !line_height.is_finite() || line_height <= 0.0 {
            26.0
        } else {
            line_height.clamp(10.0, 72.0)
        };
        self.clamp_scroll(total_lines);
    }

    pub fn gutter_digits(total_lines: usize) -> usize {
        let lines = total_lines.max(1);
        (lines.ilog10() as usize + 1).max(3)
    }

    pub fn gutter_width_logical(total_lines: usize) -> f32 {
        Self::gutter_width_logical_for_cell(total_lines, MONO_CELL_WIDTH_LOGICAL)
    }

    pub fn gutter_width_logical_for_cell(total_lines: usize, cell_w_logical: f32) -> f32 {
        Self::gutter_digits(total_lines) as f32 * cell_w_logical
            + GUTTER_PAD_X_LOGICAL * 2.0
            + GUTTER_DIFF_STRIP_W_LOGICAL
    }

    pub fn metrics(&self, total_lines: usize) -> LayoutMetrics {
        self.metrics_for_panes(None, [total_lines, total_lines])
    }

    pub fn metrics_for_panes(
        &self,
        split: Option<(SplitAxis, f32, usize)>,
        total_lines: [usize; 2],
    ) -> LayoutMetrics {
        let scale = self.scale_factor_f32();
        let screen_w_px = self.viewport_width_px as f32;
        let screen_h_px = self.viewport_height_px as f32;
        if self.zen_mode {
            let max_col_px = (self.zen_max_width_logical * scale).round().max(0.0);
            let col_w_px = screen_w_px.min(max_col_px);
            let col_x_px = ((screen_w_px - col_w_px) * 0.5).max(0.0).round();
            let pane_rect_px = [col_x_px, 0.0, col_w_px, screen_h_px.max(0.0)];
            let p0 = self.build_pane_rect(
                pane_rect_px,
                total_lines[0],
                Some([col_x_px, 0.0, col_w_px, 0.0]),
            );
            return LayoutMetrics {
                screen_w_px,
                screen_h_px,
                scale_factor: scale,
                tab_bar_h_px: 0.0,
                editor_top_y_px: 0.0,
                gutter_w_px: p0.gutter_w_px,
                text_origin_x_px: p0.text_origin_x_px,
                editor_bottom_y_px: screen_h_px.max(0.0),
                panes_bottom_y_px: screen_h_px.max(0.0),
                status_h_px: 0.0,
                sidebar_visible: false,
                show_line_numbers: self.show_line_numbers,
                show_status_bar: false,
                terminal_visible: false,
                sidebar_w_px: 0.0,
                sidebar_rect_px: [0.0; 4],
                sidebar_border_rect_px: [0.0; 4],
                sidebar_resize_handle_rect_px: [0.0; 4],
                tab_bar_rect_px: [col_x_px, 0.0, col_w_px, 0.0],
                gutter_rect_px: p0.gutter,
                gutter_border_rect_px: p0.gutter_border,
                editor_canvas_rect_px: p0.editor,
                status_bar_rect_px: [0.0; 4],
                terminal_rect_px: [0.0; 4],
                terminal_border_rect_px: [0.0; 4],
                terminal_header_rect_px: [0.0; 4],
                terminal_body_rect_px: [0.0; 4],
                terminal_resize_handle_rect_px: [0.0; 4],
                pane_count: 1,
                panes: [p0, PaneRect::zero()],
                split_divider: None,
                active_pane_index: 0,
                sidebar_top_filler_rect_px: [0.0; 4],
            };
        }
        let tab_bar_h_px = (TAB_BAR_HEIGHT_LOGICAL * scale).round().min(screen_h_px);
        let editor_top_y_px = tab_bar_h_px;

        let status_h_px = if self.show_status_bar {
            (STATUS_BAR_HEIGHT_LOGICAL * scale)
                .round()
                .min((screen_h_px - tab_bar_h_px).max(0.0))
        } else {
            0.0
        };
        let editor_bottom_y_px = (screen_h_px - status_h_px).max(editor_top_y_px);
        let status_bar_rect_px = [0.0, editor_bottom_y_px, screen_w_px, status_h_px];
        let editor_h_px = (editor_bottom_y_px - editor_top_y_px).max(0.0);

        let sidebar_w_px = if self.sidebar_visible && screen_w_px > 1.0 {
            (self
                .sidebar_width_logical
                .clamp(SIDEBAR_MIN_WIDTH_LOGICAL, SIDEBAR_MAX_WIDTH_LOGICAL)
                * scale)
                .round()
                .min((screen_w_px - 1.0).max(0.0))
        } else {
            0.0
        };
        let has_sidebar = self.sidebar_visible && sidebar_w_px > 0.0;
        let sidebar_rect_px = [0.0, editor_top_y_px, sidebar_w_px, editor_h_px];
        let sidebar_border_rect_px = if has_sidebar {
            [sidebar_w_px, editor_top_y_px, 1.0, editor_h_px]
        } else {
            [0.0; 4]
        };
        let sidebar_resize_handle_rect_px = if has_sidebar {
            [
                (sidebar_w_px - 2.0 * scale).max(0.0),
                editor_top_y_px,
                4.0 * scale,
                editor_h_px,
            ]
        } else {
            [0.0; 4]
        };
        let editor_left_x_px = if has_sidebar { sidebar_w_px + 1.0 } else { 0.0 };
        let cell_w = self.mono_cell_width_logical();

        let avail_workspace_px = (editor_bottom_y_px - editor_top_y_px).max(0.0);
        let screen_h_logical = (screen_h_px / scale).max(0.0);
        let max_term_logical =
            (screen_h_logical * TERMINAL_MAX_HEIGHT_RATIO).max(TERMINAL_MIN_HEIGHT_LOGICAL);
        let desired_term_h_px = (self
            .terminal_height_logical
            .clamp(TERMINAL_MIN_HEIGHT_LOGICAL, max_term_logical)
            * scale)
            .round();
        let terminal_h_px = if self.terminal_visible {
            desired_term_h_px.min(avail_workspace_px)
        } else {
            0.0
        };
        let panes_bottom_y_px = (editor_bottom_y_px - terminal_h_px).max(editor_top_y_px);
        let term_avail_w = (screen_w_px - editor_left_x_px).max(0.0);
        let term_border_h = if terminal_h_px >= 1.0 { 1.0 } else { 0.0 };
        let term_header_h_px = (TERMINAL_HEADER_HEIGHT_LOGICAL * scale)
            .round()
            .min((terminal_h_px - term_border_h).max(0.0));
        let term_body_h_px = (terminal_h_px - term_border_h - term_header_h_px).max(0.0);

        let terminal_rect_px = [
            editor_left_x_px,
            panes_bottom_y_px,
            term_avail_w,
            terminal_h_px,
        ];
        let terminal_border_rect_px = [
            editor_left_x_px,
            panes_bottom_y_px,
            term_avail_w,
            term_border_h,
        ];
        let terminal_header_rect_px = [
            editor_left_x_px,
            panes_bottom_y_px + term_border_h,
            term_avail_w,
            term_header_h_px,
        ];
        let terminal_body_rect_px = [
            editor_left_x_px,
            panes_bottom_y_px + term_border_h + term_header_h_px,
            term_avail_w,
            term_body_h_px,
        ];
        let terminal_resize_handle_rect_px = [
            editor_left_x_px,
            (panes_bottom_y_px - 2.0 * scale).max(0.0),
            term_avail_w,
            if self.terminal_visible && terminal_h_px > 0.0 {
                TERMINAL_RESIZE_HANDLE_LOGICAL * scale
            } else {
                0.0
            },
        ];

        let build_pane = |pane_rect_px: [f32; 4],
                          pane_total_lines: usize,
                          tab_bar_override: Option<[f32; 4]>|
         -> PaneRect {
            let [px, py, pw, ph] = pane_rect_px;
            let pw = pw.max(0.0);
            let ph = ph.max(0.0);
            let pane_tab_h = tab_bar_h_px.min(ph);
            let tab_bar = tab_bar_override.unwrap_or([px, py, pw, pane_tab_h]);
            let border_h = if tab_bar[3] >= 1.0 {
                1.0
            } else {
                tab_bar[3].max(0.0)
            };
            let tab_bar_border = [
                tab_bar[0],
                tab_bar[1] + (tab_bar[3] - border_h).max(0.0),
                tab_bar[2],
                border_h,
            ];
            let pane_editor_top = py + pane_tab_h;
            let pane_editor_bottom = py + ph;
            let pane_editor_h = (pane_editor_bottom - pane_editor_top).max(0.0);
            let gutter_w_px = if self.show_line_numbers {
                (Self::gutter_width_logical_for_cell(pane_total_lines, cell_w) * scale)
                    .round()
                    .min(pw)
            } else {
                0.0
            };
            let gutter = [px, pane_editor_top, gutter_w_px, pane_editor_h];
            let diff_strip = if self.show_line_numbers && gutter_w_px > 0.0 {
                let strip_w_px = (GUTTER_DIFF_STRIP_W_LOGICAL * scale)
                    .round()
                    .min(gutter_w_px);
                [
                    px + gutter_w_px - strip_w_px,
                    pane_editor_top,
                    strip_w_px,
                    pane_editor_h,
                ]
            } else {
                [0.0; 4]
            };
            let gutter_border_x = px + gutter_w_px;
            let gutter_border_w = if self.show_line_numbers && gutter_border_x < px + pw {
                1.0
            } else {
                0.0
            };
            let gutter_border = [
                gutter_border_x,
                pane_editor_top,
                gutter_border_w,
                pane_editor_h,
            ];
            let canvas_x = gutter_border_x + gutter_border_w;
            let canvas_w = ((px + pw) - canvas_x).max(0.0);
            let editor = [canvas_x, pane_editor_top, canvas_w, pane_editor_h];
            let text_origin_x_px = canvas_x + (TEXT_PAD_X_LOGICAL * scale).round();
            let status_hint = [px, pane_editor_bottom, pw, 0.0];

            PaneRect {
                pane_rect_px: [px, py, pw, ph],
                tab_bar,
                tab_bar_border,
                gutter,
                diff_strip,
                gutter_border,
                editor,
                status_hint,
                text_origin_x_px,
                editor_top_y_px: pane_editor_top,
                editor_bottom_y_px: pane_editor_bottom,
                gutter_w_px,
            }
        };

        if let Some((axis, raw_ratio, active_pane)) = split {
            let ratio = if raw_ratio.is_finite() {
                raw_ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
            } else {
                DEFAULT_SPLIT_RATIO
            };
            let active_pane_index = active_pane.min(1);
            let sidebar_top_filler_rect_px = if has_sidebar {
                [0.0, 0.0, sidebar_w_px, tab_bar_h_px]
            } else {
                [0.0; 4]
            };

            let avail_x = editor_left_x_px;
            let avail_w = (screen_w_px - editor_left_x_px).max(0.0);
            let avail_h = panes_bottom_y_px.max(0.0);

            let (pane0_rect, pane1_rect, split_divider) = match axis {
                SplitAxis::Vertical => {
                    let divider_w = if avail_w >= 1.0 { 1.0 } else { 0.0 };
                    let usable_w = (avail_w - divider_w).max(0.0);
                    let p0_w = (usable_w * ratio).round().min(usable_w);
                    let divider_x = avail_x + p0_w;
                    let p1_x = divider_x + divider_w;
                    let p1_w = (avail_x + avail_w - p1_x).max(0.0);

                    let hit_x = (divider_x - 2.0 * scale).max(avail_x);
                    let hit_right = (divider_x + 2.0 * scale).min(avail_x + avail_w);
                    let hit_rect_px = [hit_x, 0.0, (hit_right - hit_x).max(0.0), avail_h];
                    let divider = SplitDividerMetrics {
                        axis,
                        line_rect_px: [divider_x, 0.0, divider_w, avail_h],
                        hit_rect_px,
                    };
                    (
                        [avail_x, 0.0, p0_w, avail_h],
                        [p1_x, 0.0, p1_w, avail_h],
                        Some(divider),
                    )
                }
                SplitAxis::Horizontal => {
                    let divider_h = if avail_h >= 1.0 { 1.0 } else { 0.0 };
                    let usable_h = (avail_h - divider_h).max(0.0);
                    let p0_h = (usable_h * ratio).round().min(usable_h);
                    let divider_y = p0_h;
                    let p1_y = divider_y + divider_h;
                    let p1_h = (avail_h - p1_y).max(0.0);

                    let hit_y = (divider_y - 2.0 * scale).max(0.0);
                    let hit_bottom = (divider_y + 2.0 * scale).min(avail_h);
                    let hit_rect_px = [avail_x, hit_y, avail_w, (hit_bottom - hit_y).max(0.0)];
                    let divider = SplitDividerMetrics {
                        axis,
                        line_rect_px: [avail_x, divider_y, avail_w, divider_h],
                        hit_rect_px,
                    };
                    (
                        [avail_x, 0.0, avail_w, p0_h],
                        [avail_x, p1_y, avail_w, p1_h],
                        Some(divider),
                    )
                }
            };

            let p0 = build_pane(pane0_rect, total_lines[0], None);
            let p1 = build_pane(pane1_rect, total_lines[1], None);
            let active = if active_pane_index == 0 { p0 } else { p1 };

            LayoutMetrics {
                screen_w_px,
                screen_h_px,
                scale_factor: scale,
                tab_bar_h_px,
                editor_top_y_px,
                gutter_w_px: active.gutter_w_px,
                text_origin_x_px: active.text_origin_x_px,
                editor_bottom_y_px,
                panes_bottom_y_px,
                status_h_px,
                sidebar_visible: self.sidebar_visible,
                show_line_numbers: self.show_line_numbers,
                show_status_bar: self.show_status_bar,
                terminal_visible: self.terminal_visible,
                sidebar_w_px,
                sidebar_rect_px,
                sidebar_border_rect_px,
                sidebar_resize_handle_rect_px,
                tab_bar_rect_px: active.tab_bar,
                gutter_rect_px: active.gutter,
                gutter_border_rect_px: active.gutter_border,
                editor_canvas_rect_px: active.editor,
                status_bar_rect_px,
                terminal_rect_px,
                terminal_border_rect_px,
                terminal_header_rect_px,
                terminal_body_rect_px,
                terminal_resize_handle_rect_px,
                pane_count: 2,
                panes: [p0, p1],
                split_divider,
                active_pane_index,
                sidebar_top_filler_rect_px,
            }
        } else {
            let tab_bar_rect_px = [0.0, 0.0, screen_w_px, tab_bar_h_px];
            let pane0_rect = [
                editor_left_x_px,
                0.0,
                (screen_w_px - editor_left_x_px).max(0.0),
                panes_bottom_y_px,
            ];
            let p0 = build_pane(pane0_rect, total_lines[0], Some(tab_bar_rect_px));

            LayoutMetrics {
                screen_w_px,
                screen_h_px,
                scale_factor: scale,
                tab_bar_h_px,
                editor_top_y_px,
                gutter_w_px: p0.gutter_w_px,
                text_origin_x_px: p0.text_origin_x_px,
                editor_bottom_y_px,
                panes_bottom_y_px,
                status_h_px,
                sidebar_visible: self.sidebar_visible,
                show_line_numbers: self.show_line_numbers,
                show_status_bar: self.show_status_bar,
                terminal_visible: self.terminal_visible,
                sidebar_w_px,
                sidebar_rect_px,
                sidebar_border_rect_px,
                sidebar_resize_handle_rect_px,
                tab_bar_rect_px,
                gutter_rect_px: p0.gutter,
                gutter_border_rect_px: p0.gutter_border,
                editor_canvas_rect_px: p0.editor,
                status_bar_rect_px,
                terminal_rect_px,
                terminal_border_rect_px,
                terminal_header_rect_px,
                terminal_body_rect_px,
                terminal_resize_handle_rect_px,
                pane_count: 1,
                panes: [p0, PaneRect::zero()],
                split_divider: None,
                active_pane_index: 0,
                sidebar_top_filler_rect_px: [0.0; 4],
            }
        }
    }

    pub fn workspace_area_rect(&self) -> [f32; 4] {
        let base = self.metrics(1);
        let avail_x = if base.sidebar_visible {
            base.sidebar_w_px + base.sidebar_border_rect_px[2]
        } else {
            0.0
        };
        let avail_w = (base.screen_w_px - avail_x).max(0.0);
        let avail_h = base.panes_bottom_y_px.max(0.0);
        [avail_x, 0.0, avail_w, avail_h]
    }

    pub fn build_pane_rect(
        &self,
        pane_rect_px: [f32; 4],
        pane_total_lines: usize,
        tab_bar_override: Option<[f32; 4]>,
    ) -> PaneRect {
        let scale = self.scale_factor_f32();
        let tab_bar_h_px = (TAB_BAR_HEIGHT_LOGICAL * scale).round();
        let cell_w = self.mono_cell_width_logical();
        let [px, py, pw, ph] = pane_rect_px;
        let pw = pw.max(0.0);
        let ph = ph.max(0.0);
        let pane_tab_h = tab_bar_h_px.min(ph);
        let tab_bar = tab_bar_override.unwrap_or([px, py, pw, pane_tab_h]);
        let border_h = if tab_bar[3] >= 1.0 {
            1.0
        } else {
            tab_bar[3].max(0.0)
        };
        let tab_bar_border = [
            tab_bar[0],
            tab_bar[1] + (tab_bar[3] - border_h).max(0.0),
            tab_bar[2],
            border_h,
        ];
        let pane_editor_top = py + pane_tab_h;
        let pane_editor_bottom = py + ph;
        let pane_editor_h = (pane_editor_bottom - pane_editor_top).max(0.0);
        let gutter_w_px = if self.show_line_numbers {
            (Self::gutter_width_logical_for_cell(pane_total_lines, cell_w) * scale)
                .round()
                .min(pw)
        } else {
            0.0
        };
        let gutter = [px, pane_editor_top, gutter_w_px, pane_editor_h];
        let diff_strip = if self.show_line_numbers && gutter_w_px > 0.0 {
            let strip_w_px = (GUTTER_DIFF_STRIP_W_LOGICAL * scale)
                .round()
                .min(gutter_w_px);
            [
                px + gutter_w_px - strip_w_px,
                pane_editor_top,
                strip_w_px,
                pane_editor_h,
            ]
        } else {
            [0.0; 4]
        };
        let gutter_border_x = px + gutter_w_px;
        let gutter_border_w = if self.show_line_numbers && gutter_border_x < px + pw {
            1.0
        } else {
            0.0
        };
        let gutter_border = [
            gutter_border_x,
            pane_editor_top,
            gutter_border_w,
            pane_editor_h,
        ];
        let canvas_x = gutter_border_x + gutter_border_w;
        let canvas_w = ((px + pw) - canvas_x).max(0.0);
        let editor = [canvas_x, pane_editor_top, canvas_w, pane_editor_h];
        let text_origin_x_px = canvas_x + (TEXT_PAD_X_LOGICAL * scale).round();
        let status_hint = [px, pane_editor_bottom, pw, 0.0];

        PaneRect {
            pane_rect_px: [px, py, pw, ph],
            tab_bar,
            tab_bar_border,
            gutter,
            diff_strip,
            gutter_border,
            editor,
            status_hint,
            text_origin_x_px,
            editor_top_y_px: pane_editor_top,
            editor_bottom_y_px: pane_editor_bottom,
            gutter_w_px,
        }
    }

    pub fn editor_height_logical_for_pane(&self, pane: &PaneRect) -> f32 {
        let scale = self.scale_factor_f32();
        ((pane.editor_bottom_y_px - pane.editor_top_y_px).max(0.0)) / scale
    }

    pub fn max_scroll_logical_for_height(&self, editor_h_logical: f32, total_lines: usize) -> f32 {
        self.max_scroll_logical_for_height_with_folds(editor_h_logical, total_lines, None)
    }

    pub fn max_scroll_logical_for_height_with_folds(
        &self,
        editor_h_logical: f32,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> f32 {
        let total = fold_map
            .map_or(total_lines, VisualLineMap::visual_line_count)
            .max(1);
        let content_height =
            TOP_PAD_LOGICAL + total as f32 * self.line_height_logical + BOTTOM_PAD_LOGICAL;
        (content_height - editor_h_logical.max(0.0)).max(0.0)
    }

    pub fn clamp_scroll_for_pane(&self, scroll_y: f32, pane: &PaneRect, total_lines: usize) -> f32 {
        self.clamp_scroll_for_pane_with_folds(scroll_y, pane, total_lines, None)
    }

    pub fn clamp_scroll_for_pane_with_folds(
        &self,
        scroll_y: f32,
        pane: &PaneRect,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> f32 {
        let sy = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        let max_scroll = self.max_scroll_logical_for_height_with_folds(
            self.editor_height_logical_for_pane(pane),
            total_lines,
            fold_map,
        );
        if !max_scroll.is_finite() {
            return 0.0;
        }
        sy.clamp(0.0, max_scroll.max(0.0))
    }

    pub fn scroll_wheel_lines_for_pane(
        &self,
        scroll_y: f32,
        lines_delta_y: f32,
        pane: &PaneRect,
        total_lines: usize,
    ) -> f32 {
        self.scroll_wheel_lines_for_pane_with_folds(
            scroll_y,
            lines_delta_y,
            pane,
            total_lines,
            None,
        )
    }

    pub fn scroll_wheel_lines_for_pane_with_folds(
        &self,
        scroll_y: f32,
        lines_delta_y: f32,
        pane: &PaneRect,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> f32 {
        let base = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        if !lines_delta_y.is_finite() {
            return self.clamp_scroll_for_pane_with_folds(base, pane, total_lines, fold_map);
        }
        let next = base - lines_delta_y * 3.0 * self.line_height_logical;
        self.clamp_scroll_for_pane_with_folds(next, pane, total_lines, fold_map)
    }

    pub fn scroll_wheel_pixels_for_pane(
        &self,
        scroll_y: f32,
        pixel_delta_y: f64,
        pane: &PaneRect,
        total_lines: usize,
    ) -> f32 {
        self.scroll_wheel_pixels_for_pane_with_folds(
            scroll_y,
            pixel_delta_y,
            pane,
            total_lines,
            None,
        )
    }

    pub fn scroll_wheel_pixels_for_pane_with_folds(
        &self,
        scroll_y: f32,
        pixel_delta_y: f64,
        pane: &PaneRect,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> f32 {
        let base = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        if !pixel_delta_y.is_finite() {
            return self.clamp_scroll_for_pane_with_folds(base, pane, total_lines, fold_map);
        }
        let delta_logical = -(pixel_delta_y as f32) / self.scale_factor_f32();
        self.clamp_scroll_for_pane_with_folds(base + delta_logical, pane, total_lines, fold_map)
    }

    pub fn visible_line_range_for_pane(
        &self,
        scroll_y: f32,
        pane: &PaneRect,
        total_lines: usize,
    ) -> Range<usize> {
        self.visible_line_range_for_pane_with_folds(scroll_y, pane, total_lines, None)
    }

    /// Returns the visible visual-line range (which equals document lines when `fold_map` is `None`).
    pub fn visible_line_range_for_pane_with_folds(
        &self,
        scroll_y: f32,
        pane: &PaneRect,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> Range<usize> {
        let total = fold_map
            .map_or(total_lines, VisualLineMap::visual_line_count)
            .max(1);
        let editor_h = self.editor_height_logical_for_pane(pane);
        if editor_h <= 0.0 {
            return 0..0;
        }
        let sy = if scroll_y.is_finite() {
            scroll_y.max(0.0)
        } else {
            0.0
        };
        let top_content = sy - TOP_PAD_LOGICAL;
        let bottom_content = sy + editor_h - TOP_PAD_LOGICAL;
        if bottom_content <= 0.0 {
            return 0..0;
        }

        let first = (top_content / self.line_height_logical).floor().max(0.0) as usize;
        let first = first.min(total);
        let last = (bottom_content / self.line_height_logical).ceil().max(0.0) as usize;
        let last = last.clamp(first, total);
        first..last
    }

    pub fn ensure_cursor_visible_in_pane(
        &self,
        scroll_y: f32,
        cursor_line: usize,
        pane: &PaneRect,
        total_lines: usize,
    ) -> f32 {
        self.ensure_cursor_visible_in_pane_with_folds(
            scroll_y,
            cursor_line,
            pane,
            total_lines,
            None,
        )
    }

    pub fn ensure_cursor_visible_in_pane_with_folds(
        &self,
        scroll_y: f32,
        cursor_line: usize,
        pane: &PaneRect,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> f32 {
        let mut sy = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        let visible_h = self.editor_height_logical_for_pane(pane);
        if visible_h <= 0.0 {
            return self.clamp_scroll_for_pane_with_folds(sy, pane, total_lines, fold_map);
        }
        let clamped_doc_line = cursor_line.min(total_lines.saturating_sub(1));
        let visual_line = fold_map.map_or(clamped_doc_line, |m| {
            m.doc_to_nearest_visual(clamped_doc_line)
                .unwrap_or(0)
                .min(m.visual_line_count().saturating_sub(1))
        });
        let line_top = TOP_PAD_LOGICAL + visual_line as f32 * self.line_height_logical;
        let line_bottom = line_top + self.line_height_logical;

        if line_top - TOP_PAD_LOGICAL < sy && visual_line == 0 {
            sy = 0.0;
        } else if line_top < sy {
            sy = line_top;
        } else if line_bottom > sy + visible_h {
            sy = line_bottom - visible_h;
        }
        self.clamp_scroll_for_pane_with_folds(sy, pane, total_lines, fold_map)
    }

    pub fn center_on_line_in_pane(&self, pane: &PaneRect, line: usize, total_lines: usize) -> f32 {
        self.center_on_line_in_pane_with_folds(pane, line, total_lines, None)
    }

    pub fn center_on_line_in_pane_with_folds(
        &self,
        pane: &PaneRect,
        line: usize,
        total_lines: usize,
        fold_map: Option<&VisualLineMap>,
    ) -> f32 {
        let clamped_line = line.min(total_lines.saturating_sub(1));
        let visual_line = fold_map.map_or(clamped_line, |m| {
            m.doc_to_nearest_visual(clamped_line)
                .unwrap_or(0)
                .min(m.visual_line_count().saturating_sub(1))
        });
        let visible_h = self.editor_height_logical_for_pane(pane);
        let sy = TOP_PAD_LOGICAL + (visual_line as f32 + 0.5) * self.line_height_logical
            - visible_h * 0.5;
        self.clamp_scroll_for_pane_with_folds(sy, pane, total_lines, fold_map)
    }

    pub fn text_area_top_px_for_pane(
        &self,
        scroll_y: f32,
        pane: &PaneRect,
        first_visible_line: usize,
    ) -> f32 {
        let scale = self.scale_factor_f32();
        let sy = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        pane.editor_top_y_px
            + (TOP_PAD_LOGICAL + first_visible_line as f32 * self.line_height_logical - sy) * scale
    }

    pub fn caret_rect_px_in_pane(
        &self,
        scroll_y: f32,
        pane: &PaneRect,
        cursor_line: usize,
        cursor_advance_logical: f32,
        caret_w_logical: f32,
    ) -> Option<[f32; 4]> {
        self.caret_rect_px_in_pane_scrolled(
            scroll_y,
            0.0,
            pane,
            cursor_line,
            cursor_advance_logical,
            caret_w_logical,
        )
    }

    pub fn caret_rect_px_in_pane_scrolled(
        &self,
        scroll_y: f32,
        scroll_x: f32,
        pane: &PaneRect,
        cursor_line: usize,
        cursor_advance_logical: f32,
        caret_w_logical: f32,
    ) -> Option<[f32; 4]> {
        self.caret_rect_px_in_pane_scrolled_ex(
            scroll_y,
            scroll_x,
            pane,
            cursor_line,
            0,
            cursor_advance_logical,
            caret_w_logical,
            None,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn caret_rect_px_in_pane_scrolled_ex(
        &self,
        scroll_y: f32,
        scroll_x: f32,
        pane: &PaneRect,
        cursor_line: usize,
        cursor_col: usize,
        cursor_advance_logical: f32,
        caret_w_logical: f32,
        fold_map: Option<&VisualLineMap>,
        inlay_hints: &[InlayHintItem],
    ) -> Option<[f32; 4]> {
        self.caret_rect_px_in_pane_scrolled_for_line(
            scroll_y,
            scroll_x,
            pane,
            cursor_line,
            cursor_col,
            cursor_advance_logical,
            caret_w_logical,
            fold_map,
            inlay_hints,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn caret_rect_px_in_pane_scrolled_for_line(
        &self,
        scroll_y: f32,
        scroll_x: f32,
        pane: &PaneRect,
        cursor_line: usize,
        cursor_col: usize,
        cursor_advance_logical: f32,
        caret_w_logical: f32,
        fold_map: Option<&VisualLineMap>,
        inlay_hints: &[InlayHintItem],
        line_text: Option<&str>,
    ) -> Option<[f32; 4]> {
        let pane_right_x = pane.editor[0] + pane.editor[2];
        if pane.editor_bottom_y_px <= pane.editor_top_y_px
            || pane_right_x <= pane.text_origin_x_px
            || !caret_w_logical.is_finite()
            || caret_w_logical <= 0.0
        {
            return None;
        }

        let visual_line = match fold_map {
            Some(map) => map.doc_to_visual(cursor_line)?,
            None => cursor_line,
        };

        let scale = self.scale_factor_f32();
        let sy = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        let sx = if scroll_x.is_finite() {
            scroll_x.max(0.0)
        } else {
            0.0
        };
        let y_unclipped = pane.editor_top_y_px
            + (TOP_PAD_LOGICAL + visual_line as f32 * self.line_height_logical - sy) * scale;
        let h_unclipped = self.line_height_logical * scale;

        let y_start = y_unclipped.max(pane.editor_top_y_px);
        let y_end = (y_unclipped + h_unclipped).min(pane.editor_bottom_y_px);
        if y_end <= y_start {
            return None;
        }

        let caret_w = (caret_w_logical * scale).round().max(1.0);
        let hint_extra_logical = if inlay_hints.is_empty() {
            0.0
        } else {
            inlay_hint_extra_cols_before_for_line(inlay_hints, cursor_line, line_text, cursor_col)
                as f32
                * self.mono_cell_width_logical()
        };
        let adv = if cursor_advance_logical.is_finite() {
            cursor_advance_logical.max(0.0) + hint_extra_logical
        } else {
            hint_extra_logical
        };
        let clip_left = pane.editor[0].max(0.0);
        let x = pane.text_origin_x_px + (adv - sx) * scale;
        if x + caret_w <= clip_left || x >= pane_right_x {
            return None;
        }

        let x_clipped = x.max(clip_left);
        let w_clipped = (x + caret_w).min(pane_right_x) - x_clipped;
        if w_clipped <= 0.0 {
            return None;
        }

        Some([x_clipped, y_start, w_clipped, y_end - y_start])
    }

    pub fn editor_bottom_logical(&self) -> f32 {
        let scale = self.scale_factor_f32();
        let screen_h_px = self.viewport_height_px as f32;
        let status_h_px = if self.show_status_bar && !self.zen_mode {
            (STATUS_BAR_HEIGHT_LOGICAL * scale).round().min(screen_h_px)
        } else {
            0.0
        };
        ((screen_h_px - status_h_px).max(0.0)) / scale
    }

    pub fn editor_height_logical(&self) -> f32 {
        let scale = self.scale_factor_f32();
        let screen_h_px = self.viewport_height_px as f32;
        if self.zen_mode {
            return screen_h_px.max(0.0) / scale;
        }
        let tab_bar_h_px = (TAB_BAR_HEIGHT_LOGICAL * scale).round().min(screen_h_px);
        let status_h_px = if self.show_status_bar {
            (STATUS_BAR_HEIGHT_LOGICAL * scale)
                .round()
                .min((screen_h_px - tab_bar_h_px).max(0.0))
        } else {
            0.0
        };
        let editor_bottom_y_px = (screen_h_px - status_h_px).max(tab_bar_h_px);
        let avail_workspace_px = (editor_bottom_y_px - tab_bar_h_px).max(0.0);
        let screen_h_logical = (screen_h_px / scale).max(0.0);
        let max_term_logical =
            (screen_h_logical * TERMINAL_MAX_HEIGHT_RATIO).max(TERMINAL_MIN_HEIGHT_LOGICAL);
        let desired_term_h_px = (self
            .terminal_height_logical
            .clamp(TERMINAL_MIN_HEIGHT_LOGICAL, max_term_logical)
            * scale)
            .round();
        let terminal_h_px = if self.terminal_visible {
            desired_term_h_px.min(avail_workspace_px)
        } else {
            0.0
        };
        let panes_bottom_y_px = (editor_bottom_y_px - terminal_h_px).max(tab_bar_h_px);
        ((panes_bottom_y_px - tab_bar_h_px).max(0.0)) / scale
    }

    pub fn set_scroll_y_logical(&mut self, scroll_y: f32, total_lines: usize) {
        self.scroll_y_logical = if scroll_y.is_finite() { scroll_y } else { 0.0 };
        self.clamp_scroll(total_lines);
    }

    pub fn max_scroll_logical(&self, total_lines: usize) -> f32 {
        let total = total_lines.max(1);
        let content_height =
            TOP_PAD_LOGICAL + total as f32 * self.line_height_logical + BOTTOM_PAD_LOGICAL;
        (content_height - self.editor_height_logical()).max(0.0)
    }

    pub fn clamp_scroll(&mut self, total_lines: usize) {
        if !self.scroll_y_logical.is_finite() {
            self.scroll_y_logical = 0.0;
        }
        let max_scroll = self.max_scroll_logical(total_lines);
        if !max_scroll.is_finite() {
            self.scroll_y_logical = 0.0;
            return;
        }
        self.scroll_y_logical = self.scroll_y_logical.clamp(0.0, max_scroll.max(0.0));
    }

    pub fn scroll_by_logical(&mut self, delta_logical: f32, total_lines: usize) {
        if !delta_logical.is_finite() {
            return;
        }
        self.scroll_y_logical += delta_logical;
        self.clamp_scroll(total_lines);
    }

    pub fn scroll_wheel_lines(&mut self, lines_delta_y: f32, total_lines: usize) {
        self.scroll_by_logical(-lines_delta_y * 3.0 * self.line_height_logical, total_lines);
    }

    pub fn scroll_wheel_pixels(&mut self, pixel_delta_y: f64, total_lines: usize) {
        let delta_logical = -(pixel_delta_y as f32) / self.scale_factor_f32();
        self.scroll_by_logical(delta_logical, total_lines);
    }

    pub fn ensure_cursor_visible(&mut self, cursor_line: usize, total_lines: usize) {
        let visible_h = self.editor_height_logical();
        if visible_h <= 0.0 {
            self.clamp_scroll(total_lines);
            return;
        }
        let clamped_line = cursor_line.min(total_lines.saturating_sub(1));
        let line_top = TOP_PAD_LOGICAL + clamped_line as f32 * self.line_height_logical;
        let line_bottom = line_top + self.line_height_logical;

        if line_top - TOP_PAD_LOGICAL < self.scroll_y_logical && clamped_line == 0 {
            self.scroll_y_logical = 0.0;
        } else if line_top < self.scroll_y_logical {
            self.scroll_y_logical = line_top;
        } else if line_bottom > self.scroll_y_logical + visible_h {
            self.scroll_y_logical = line_bottom - visible_h;
        }
        self.clamp_scroll(total_lines);
    }

    pub fn center_on_line(&mut self, line: usize, total_lines: usize) {
        let clamped_line = line.min(total_lines.saturating_sub(1));
        self.scroll_y_logical = TOP_PAD_LOGICAL
            + (clamped_line as f32 + 0.5) * self.line_height_logical
            - self.editor_height_logical() * 0.5;
        self.clamp_scroll(total_lines);
    }

    pub fn visible_line_range(&self, total_lines: usize) -> Range<usize> {
        let total = total_lines.max(1);
        let editor_h = self.editor_height_logical();
        if editor_h <= 0.0 {
            return 0..0;
        }

        let top_content = self.scroll_y_logical - TOP_PAD_LOGICAL;
        let bottom_content = self.scroll_y_logical + editor_h - TOP_PAD_LOGICAL;
        if bottom_content <= 0.0 {
            return 0..0;
        }

        let first = (top_content / self.line_height_logical).floor().max(0.0) as usize;
        let first = first.min(total);
        let last = (bottom_content / self.line_height_logical).ceil().max(0.0) as usize;
        let last = last.clamp(first, total);
        first..last
    }

    pub fn text_area_top_px(&self, first_visible_line: usize) -> f32 {
        let scale = self.scale_factor_f32();
        let screen_h_px = self.viewport_height_px as f32;
        let editor_top_y_px = if self.zen_mode {
            0.0
        } else {
            (TAB_BAR_HEIGHT_LOGICAL * scale).round().min(screen_h_px)
        };
        editor_top_y_px
            + (TOP_PAD_LOGICAL + first_visible_line as f32 * self.line_height_logical
                - self.scroll_y_logical)
                * scale
    }

    pub fn caret_rect_px(
        &self,
        cursor_line: usize,
        cursor_advance_logical: f32,
        total_lines: usize,
    ) -> Option<[f32; 4]> {
        let metrics = self.metrics(total_lines);
        if metrics.panes_bottom_y_px <= metrics.editor_top_y_px
            || metrics.screen_w_px <= metrics.text_origin_x_px
        {
            return None;
        }

        let scale = metrics.scale_factor;
        let y_unclipped = metrics.editor_top_y_px
            + (TOP_PAD_LOGICAL + cursor_line as f32 * self.line_height_logical
                - self.scroll_y_logical)
                * scale;
        let h_unclipped = self.line_height_logical * scale;

        let y_start = y_unclipped.max(metrics.editor_top_y_px);
        let y_end = (y_unclipped + h_unclipped).min(metrics.panes_bottom_y_px);
        if y_end <= y_start {
            return None;
        }

        let caret_w = (2.0 * scale).max(2.0).round();
        let x = metrics.text_origin_x_px + cursor_advance_logical.max(0.0) * scale;
        if x + caret_w <= metrics.text_origin_x_px || x >= metrics.screen_w_px {
            return None;
        }

        let x_clipped = x.max(metrics.text_origin_x_px);
        let w_clipped = (x + caret_w).min(metrics.screen_w_px) - x_clipped;
        if w_clipped <= 0.0 {
            return None;
        }

        Some([x_clipped, y_start, w_clipped, y_end - y_start])
    }

    pub fn is_in_editor_canvas(&self, total_lines: usize, y_px: f64) -> bool {
        let metrics = self.metrics(total_lines);
        let y = y_px as f32;
        y >= metrics.editor_top_y_px && y < metrics.panes_bottom_y_px
    }

    pub fn is_in_editor_area(&self, total_lines: usize, x_px: f64, y_px: f64) -> bool {
        self.metrics(total_lines)
            .contains_editor_area(x_px as f32, y_px as f32)
    }

    pub fn pixel_to_line_col(&self, doc: &Document, x_px: f64, y_px: f64) -> (usize, usize) {
        let total_lines = doc.len_lines().max(1);
        let metrics = self.metrics(total_lines);
        let scale = metrics.scale_factor.max(0.1);
        let rel_y_logical = (y_px as f32 - metrics.editor_top_y_px) / scale + self.scroll_y_logical
            - TOP_PAD_LOGICAL;
        let line = if rel_y_logical <= 0.0 {
            0
        } else {
            (rel_y_logical / self.line_height_logical).floor() as usize
        }
        .min(total_lines - 1);

        let rel_x_logical = ((x_px as f32 - metrics.text_origin_x_px) / scale).max(0.0);
        let line_len = doc.line_len_chars(line);
        let cell_w = self.mono_cell_width_logical();
        let col = ((rel_x_logical / cell_w).round() as usize).min(line_len);
        (line, col)
    }

    pub fn pixel_to_char_index(&self, doc: &Document, x_px: f64, y_px: f64) -> usize {
        let (line, col) = self.pixel_to_line_col(doc, x_px, y_px);
        doc.rope().line_to_char(line) + col
    }

    pub fn pixel_to_line_col_in_pane(
        &self,
        pane: &PaneRect,
        scroll_y: f32,
        doc: &Document,
        x_px: f64,
        y_px: f64,
    ) -> (usize, usize) {
        self.pixel_to_line_col_in_pane_ex(pane, scroll_y, 0.0, doc, x_px, y_px, None, &[])
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pixel_to_line_col_in_pane_ex(
        &self,
        pane: &PaneRect,
        scroll_y: f32,
        scroll_x: f32,
        doc: &Document,
        x_px: f64,
        y_px: f64,
        fold_map: Option<&VisualLineMap>,
        inlay_hints: &[InlayHintItem],
    ) -> (usize, usize) {
        let total_lines = doc.len_lines().max(1);
        let scale = self.scale_factor_f32().max(0.1);
        let sy = if scroll_y.is_finite() {
            scroll_y.max(0.0)
        } else {
            0.0
        };
        let sx = if scroll_x.is_finite() {
            scroll_x.max(0.0)
        } else {
            0.0
        };
        let rel_y_logical = (y_px as f32 - pane.editor_top_y_px) / scale + sy - TOP_PAD_LOGICAL;
        let visual_line = if rel_y_logical <= 0.0 {
            0
        } else {
            (rel_y_logical / self.line_height_logical).floor() as usize
        };
        let line = match fold_map {
            Some(map) => {
                let max_vis = map.visual_line_count().saturating_sub(1);
                map.visual_to_doc(visual_line.min(max_vis))
                    .unwrap_or(total_lines - 1)
                    .min(total_lines - 1)
            }
            None => visual_line.min(total_lines - 1),
        };

        let rel_x_logical = (((x_px as f32 - pane.text_origin_x_px) / scale) + sx).max(0.0);
        let line_len = doc.line_len_chars(line);
        let cell_w = self.mono_cell_width_logical();
        let visual_col = (rel_x_logical / cell_w).round() as usize;
        let col = if inlay_hints.iter().any(|h| h.line == line) {
            let line_text = doc.line_str(line);
            visual_col_to_doc_col_with_inlays_for_line(
                inlay_hints,
                line,
                line_text.as_deref(),
                visual_col,
            )
            .min(line_len)
        } else {
            visual_col.min(line_len)
        };
        (line, col)
    }

    pub fn pixel_to_char_index_in_pane(
        &self,
        pane: &PaneRect,
        scroll_y: f32,
        doc: &Document,
        x_px: f64,
        y_px: f64,
    ) -> usize {
        let (line, col) = self.pixel_to_line_col_in_pane(pane, scroll_y, doc, x_px, y_px);
        doc.rope().line_to_char(line) + col
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pixel_to_char_index_in_pane_ex(
        &self,
        pane: &PaneRect,
        scroll_y: f32,
        scroll_x: f32,
        doc: &Document,
        x_px: f64,
        y_px: f64,
        fold_map: Option<&VisualLineMap>,
        inlay_hints: &[InlayHintItem],
    ) -> usize {
        let (line, col) = self.pixel_to_line_col_in_pane_ex(
            pane,
            scroll_y,
            scroll_x,
            doc,
            x_px,
            y_px,
            fold_map,
            inlay_hints,
        );
        doc.rope().line_to_char(line) + col
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorTopInsets {
    pub breadcrumbs_rect_px: Option<[f32; 4]>,
    pub sticky_scroll_rect_px: Option<[f32; 4]>,
    pub content_pane: PaneRect,
}

/// Computes non-overlapping top inset rectangles for breadcrumbs and sticky scroll
/// inside `pane`, returning an adjusted `content_pane` whose gutter and editor canvas
/// start below the active insets.
pub fn pane_with_top_insets(
    pane: PaneRect,
    breadcrumbs_h_px: f32,
    sticky_scroll_h_px: f32,
) -> EditorTopInsets {
    let px = pane.pane_rect_px[0];
    let pw = pane.pane_rect_px[2].max(0.0);
    let mut top_y = pane.editor_top_y_px;
    let bottom_y = pane.editor_bottom_y_px.max(top_y);

    let bc_h = if breadcrumbs_h_px.is_finite() && breadcrumbs_h_px > 0.0 && pw > 0.0 {
        breadcrumbs_h_px.min((bottom_y - top_y).max(0.0))
    } else {
        0.0
    };
    let breadcrumbs_rect_px = if bc_h > 0.0 {
        let r = [px, top_y, pw, bc_h];
        top_y += bc_h;
        Some(r)
    } else {
        None
    };

    let ss_h = if sticky_scroll_h_px.is_finite() && sticky_scroll_h_px > 0.0 && pw > 0.0 {
        sticky_scroll_h_px.min((bottom_y - top_y).max(0.0))
    } else {
        0.0
    };
    let sticky_scroll_rect_px = if ss_h > 0.0 {
        let r = [px, top_y, pw, ss_h];
        top_y += ss_h;
        Some(r)
    } else {
        None
    };

    let new_h = (bottom_y - top_y).max(0.0);
    let mut content_pane = pane;
    content_pane.editor_top_y_px = top_y;
    content_pane.gutter[1] = top_y;
    content_pane.gutter[3] = new_h;
    content_pane.diff_strip[1] = top_y;
    content_pane.diff_strip[3] = new_h;
    content_pane.gutter_border[1] = top_y;
    content_pane.gutter_border[3] = new_h;
    content_pane.editor[1] = top_y;
    content_pane.editor[3] = new_h;

    EditorTopInsets {
        breadcrumbs_rect_px,
        sticky_scroll_rect_px,
        content_pane,
    }
}

/// Computes visible 1px vertical column ruler x-positions `(column, x_px)` for `pane`.
pub fn compute_column_ruler_x_positions(
    pane: &PaneRect,
    rulers: &[usize],
    scroll_x_logical: f32,
    cell_w_logical: f32,
    scale_factor: f32,
) -> Vec<(usize, f32)> {
    if rulers.is_empty()
        || !cell_w_logical.is_finite()
        || cell_w_logical <= 0.0
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
    {
        return Vec::new();
    }
    let scale = scale_factor.clamp(0.1, 16.0);
    let sx = if scroll_x_logical.is_finite() {
        scroll_x_logical.max(0.0)
    } else {
        0.0
    };
    let clip_left = pane.editor[0];
    let clip_right = pane.editor[0] + pane.editor[2];
    if clip_right <= clip_left || pane.editor_bottom_y_px <= pane.editor_top_y_px {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(rulers.len());
    for &col in rulers {
        if col == 0 {
            continue;
        }
        let x_px = (pane.text_origin_x_px + (col as f32 * cell_w_logical - sx) * scale).round();
        if x_px >= clip_left && x_px < clip_right {
            out.push((col, x_px));
        }
    }
    out
}

/// Computes visible 1px vertical column ruler quad rects `(column, [x, y, 1.0, h])` for `pane`.
pub fn compute_column_ruler_rects(
    pane: &PaneRect,
    rulers: &[usize],
    scroll_x_logical: f32,
    cell_w_logical: f32,
    scale_factor: f32,
) -> Vec<(usize, [f32; 4])> {
    let h = (pane.editor_bottom_y_px - pane.editor_top_y_px).max(0.0);
    if h <= 0.0 {
        return Vec::new();
    }
    compute_column_ruler_x_positions(pane, rulers, scroll_x_logical, cell_w_logical, scale_factor)
        .into_iter()
        .map(|(col, x_px)| (col, [x_px, pane.editor_top_y_px, 1.0, h]))
        .collect()
}

pub fn buffered_line_range(
    visible: Range<usize>,
    total_lines: usize,
    buffer_lines: usize,
) -> Range<usize> {
    if visible.is_empty() || total_lines == 0 {
        return 0..0;
    }
    let start = visible.start.min(total_lines).saturating_sub(buffer_lines);
    let end = visible.end.saturating_add(buffer_lines).min(total_lines);
    start..end
}

pub fn slice_visible_strings(doc: &Document, range: Range<usize>) -> (String, String) {
    if range.is_empty() {
        return (String::new(), String::new());
    }
    let digits = EditorView::gutter_digits(doc.len_lines());
    let mut gutter = String::with_capacity(range.len() * (digits + 1));
    let mut body = String::with_capacity(range.len() * 32);

    for (idx, line_idx) in range.enumerate() {
        if idx > 0 {
            gutter.push('\n');
            body.push('\n');
        }
        use std::fmt::Write as _;
        let _ = write!(gutter, "{:>width$}", line_idx + 1, width = digits);
        if let Some(line) = doc.line_str(line_idx) {
            body.push_str(&line);
        }
    }
    (gutter, body)
}

/// Builds the visible/buffered body string (`\n`-joined) and UTF-8 byte spans
/// `(Range<usize>, HighlightKind)` aligned with `body`, plus the line-number gutter string.
pub fn inlay_hint_display_text(hint: &InlayHintItem) -> String {
    let trimmed = hint.label.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match hint.kind {
        InlayHintKind::Parameter => {
            let base = trimmed.trim_end_matches(':').trim();
            format!("{base}: ")
        }
        InlayHintKind::Type => {
            let base = trimmed.trim_start_matches(':').trim();
            format!(": {base} ")
        }
        InlayHintKind::Other => format!(" {trimmed} "),
    }
}

pub fn sorted_line_inlay_hints(hints: &[InlayHintItem], line: usize) -> Vec<&InlayHintItem> {
    let mut line_hints: Vec<&InlayHintItem> = hints.iter().filter(|h| h.line == line).collect();
    line_hints.sort_by_key(|h| (h.col_utf16, matches!(h.kind, InlayHintKind::Parameter)));
    line_hints
}

pub fn inlay_hint_char_col(line_text: Option<&str>, col_utf16: u32) -> usize {
    match line_text {
        Some(s) => utf16_offset_to_char_col(s, col_utf16),
        None => col_utf16 as usize,
    }
}

fn hint_char_col(hint: &InlayHintItem, line_str: Option<&str>) -> usize {
    inlay_hint_char_col(line_str, hint.col_utf16)
}

fn utf16_offset_to_char_col(line: &str, utf16_col: u32) -> usize {
    let target = utf16_col as usize;
    let mut acc = 0usize;
    let mut chars = 0usize;
    for ch in line.chars() {
        if acc >= target {
            break;
        }
        acc += ch.len_utf16();
        chars += 1;
    }
    chars
}

pub fn inlay_hint_extra_cols_before(hints: &[InlayHintItem], line: usize, doc_col: usize) -> usize {
    inlay_hint_extra_cols_before_for_line(hints, line, None, doc_col)
}

pub fn inlay_hint_extra_cols_before_for_line(
    hints: &[InlayHintItem],
    line: usize,
    line_text: Option<&str>,
    doc_col: usize,
) -> usize {
    let mut extra = 0usize;
    for hint in sorted_line_inlay_hints(hints, line) {
        let text = inlay_hint_display_text(hint);
        if text.is_empty() {
            continue;
        }
        let hcol = inlay_hint_char_col(line_text, hint.col_utf16);
        let shifts = match hint.kind {
            InlayHintKind::Type => hcol < doc_col,
            InlayHintKind::Parameter | InlayHintKind::Other => hcol <= doc_col,
        };
        if shifts {
            extra += text.chars().count();
        }
    }
    extra
}

pub fn doc_col_to_visual_col_with_inlays(
    hints: &[InlayHintItem],
    line: usize,
    doc_col: usize,
) -> usize {
    doc_col_to_visual_col_with_inlays_for_line(hints, line, None, doc_col)
}

pub fn doc_col_to_visual_col_with_inlays_for_line(
    hints: &[InlayHintItem],
    line: usize,
    line_text: Option<&str>,
    doc_col: usize,
) -> usize {
    doc_col + inlay_hint_extra_cols_before_for_line(hints, line, line_text, doc_col)
}

pub fn visual_col_to_doc_col_with_inlays(
    hints: &[InlayHintItem],
    line: usize,
    visual_col: usize,
) -> usize {
    visual_col_to_doc_col_with_inlays_for_line(hints, line, None, visual_col)
}

pub fn visual_col_to_doc_col_with_inlays_for_line(
    hints: &[InlayHintItem],
    line: usize,
    line_text: Option<&str>,
    visual_col: usize,
) -> usize {
    let mut offset = 0usize;
    for hint in sorted_line_inlay_hints(hints, line) {
        let text = inlay_hint_display_text(hint);
        let hint_len = text.chars().count();
        if hint_len == 0 {
            continue;
        }
        let hcol = inlay_hint_char_col(line_text, hint.col_utf16);
        let hint_visual_start = hcol + offset;
        if visual_col < hint_visual_start {
            break;
        }
        if visual_col < hint_visual_start + hint_len {
            return hcol;
        }
        offset += hint_len;
    }
    visual_col.saturating_sub(offset)
}

pub fn visible_doc_lines_for_visual_range(
    visual_range: Range<usize>,
    total_lines: usize,
    fold_map: Option<&VisualLineMap>,
) -> Vec<usize> {
    if visual_range.is_empty() || total_lines == 0 {
        return Vec::new();
    }
    match fold_map {
        Some(map) => visual_range
            .filter_map(|v| map.visual_to_doc(v))
            .filter(|&d| d < total_lines)
            .collect(),
        None => {
            let s = visual_range.start.min(total_lines);
            let e = visual_range.end.min(total_lines);
            (s..e).collect()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderedInlayHint {
    pub doc_line: usize,
    pub visual_row_in_buffer: usize,
    pub visual_col_start: usize,
    pub visual_col_end: usize,
    pub byte_start_in_line: usize,
    pub byte_end_in_line: usize,
    pub text: String,
    pub kind: InlayHintKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LineSpanKind {
    Syntax(HighlightKind),
    InlayHint(InlayHintKind),
}

pub type VisibleRichSpansEx = (
    String,
    String,
    Vec<(Range<usize>, LineSpanKind)>,
    Vec<RenderedInlayHint>,
);

#[allow(clippy::too_many_arguments)]
pub fn build_visible_rich_spans_ex(
    doc: &Document,
    doc_lines: &[usize],
    highlighter: &mut SyntaxHighlighter,
    semantic_tokens: &[SemanticTokenSpan],
    inlay_hints: &[InlayHintItem],
    max_cols: usize,
) -> VisibleRichSpansEx {
    let total_lines = doc.len_lines();
    if doc_lines.is_empty() || total_lines == 0 {
        return (String::new(), String::new(), Vec::new(), Vec::new());
    }

    let line_count = doc_lines.len();
    let digits = EditorView::gutter_digits(total_lines);
    let mut gutter = String::with_capacity(line_count * (digits + 1));
    let mut body = String::with_capacity(line_count * 32);
    let mut spans: Vec<(Range<usize>, LineSpanKind)> = Vec::with_capacity(line_count * 4);
    let mut rendered_hints: Vec<RenderedInlayHint> = Vec::new();

    for (row_idx, &line_idx) in doc_lines.iter().enumerate() {
        if row_idx > 0 {
            gutter.push('\n');
            let nl_start = body.len();
            body.push('\n');
            spans.push((
                nl_start..nl_start + 1,
                LineSpanKind::Syntax(HighlightKind::Variable),
            ));
        }
        use std::fmt::Write as _;
        let _ = write!(gutter, "{:>width$}", line_idx + 1, width = digits);
        if line_idx >= total_lines {
            continue;
        }
        let mut raw_line = String::new();
        doc.append_line_prefix(line_idx, max_cols, &mut raw_line);

        let mut line_spans = highlighter
            .highlight_line_spans_capped(doc, line_idx..line_idx + 1, max_cols)
            .into_iter()
            .next()
            .unwrap_or_default();
        if !semantic_tokens.is_empty() {
            let line_start_byte = doc.rope().line_to_byte(line_idx);
            line_spans = merge_semantic_tokens_for_line(
                &line_spans,
                line_start_byte,
                raw_line.len(),
                semantic_tokens,
            );
        }

        let line_hints = sorted_line_inlay_hints(inlay_hints, line_idx);
        let body_line_start = body.len();
        if line_hints.is_empty() {
            body.push_str(&raw_line);
            if !raw_line.is_empty() {
                if line_spans.is_empty() {
                    spans.push((
                        body_line_start..body_line_start + raw_line.len(),
                        LineSpanKind::Syntax(HighlightKind::Variable),
                    ));
                } else {
                    for (r, kind) in line_spans {
                        let s = (body_line_start + r.start).min(body.len());
                        let e = (body_line_start + r.end).min(body.len()).max(s);
                        if e > s {
                            spans.push((s..e, LineSpanKind::Syntax(kind)));
                        }
                    }
                }
            }
            continue;
        }

        // Build styled segments interleaving raw_line spans and inline inlay hints.
        let mut normalized_spans: Vec<(Range<usize>, HighlightKind)> = if line_spans.is_empty() {
            if raw_line.is_empty() {
                Vec::new()
            } else {
                vec![(0..raw_line.len(), HighlightKind::Variable)]
            }
        } else {
            line_spans
        };
        normalized_spans.sort_by_key(|(r, _)| r.start);

        let raw_chars: usize = raw_line.chars().count();
        let mut hints_with_byte_pos: Vec<(usize, String, InlayHintKind)> = Vec::new();
        for h in line_hints {
            let text = inlay_hint_display_text(h);
            if text.is_empty() {
                continue;
            }
            let clamped_col = hint_char_col(h, Some(&raw_line)).min(raw_chars);
            let byte_pos = line_local_byte_offset(&raw_line, clamped_col);
            hints_with_byte_pos.push((byte_pos, text, h.kind));
        }

        let mut raw_cursor = 0usize;
        let mut span_idx = 0usize;
        let mut hint_idx = 0usize;
        let mut visual_col = 0usize;

        while raw_cursor < raw_line.len() || hint_idx < hints_with_byte_pos.len() {
            while hint_idx < hints_with_byte_pos.len()
                && hints_with_byte_pos[hint_idx].0 <= raw_cursor
            {
                let (_, ref htext, hkind) = hints_with_byte_pos[hint_idx];
                let hs = body.len();
                let byte_start_in_line = hs - body_line_start;
                body.push_str(htext);
                let he = body.len();
                let byte_end_in_line = he - body_line_start;
                let hchars = htext.chars().count();
                spans.push((hs..he, LineSpanKind::InlayHint(hkind)));
                rendered_hints.push(RenderedInlayHint {
                    doc_line: line_idx,
                    visual_row_in_buffer: row_idx,
                    visual_col_start: visual_col,
                    visual_col_end: visual_col + hchars,
                    byte_start_in_line,
                    byte_end_in_line,
                    text: htext.clone(),
                    kind: hkind,
                });
                visual_col += hchars;
                hint_idx += 1;
            }
            if raw_cursor >= raw_line.len() {
                break;
            }
            let next_hint_byte = hints_with_byte_pos
                .get(hint_idx)
                .map_or(raw_line.len(), |(pos, _, _)| (*pos).min(raw_line.len()));
            while span_idx < normalized_spans.len()
                && normalized_spans[span_idx].0.end <= raw_cursor
            {
                span_idx += 1;
            }
            let (seg_end, kind) = if let Some((sr, sk)) = normalized_spans.get(span_idx) {
                if sr.start > raw_cursor {
                    (sr.start.min(next_hint_byte), HighlightKind::Variable)
                } else {
                    (sr.end.min(next_hint_byte), *sk)
                }
            } else {
                (next_hint_byte, HighlightKind::Variable)
            };
            let seg_end = seg_end.max(raw_cursor + 1).min(raw_line.len());
            let seg = &raw_line[raw_cursor..seg_end];
            let gs = body.len();
            body.push_str(seg);
            let ge = body.len();
            spans.push((gs..ge, LineSpanKind::Syntax(kind)));
            visual_col += seg.chars().count();
            raw_cursor = seg_end;
        }
    }

    (gutter, body, spans, rendered_hints)
}

pub fn build_visible_rich_spans(
    doc: &Document,
    range: Range<usize>,
    highlighter: &mut SyntaxHighlighter,
) -> (String, String, Vec<(Range<usize>, HighlightKind)>) {
    build_visible_rich_spans_capped(doc, range, highlighter, usize::MAX)
}

/// Clamp for how many columns of each line are shaped/highlighted.
pub fn max_shaped_cols(editor_logical_w: f32, cell_w_logical: f32) -> usize {
    let half_cell = (cell_w_logical * 0.5).max(0.01);
    let cols = (editor_logical_w.max(0.0) / half_cell).ceil();
    let cols = if cols.is_finite() {
        cols as usize
    } else {
        2048
    };
    cols.saturating_add(64).clamp(256, 2048)
}

/// Like [`build_visible_rich_spans`], but only the first `max_cols` characters of
/// each line are emitted/highlighted (guards against ultra-long lines).
pub fn build_visible_rich_spans_capped(
    doc: &Document,
    range: Range<usize>,
    highlighter: &mut SyntaxHighlighter,
    max_cols: usize,
) -> (String, String, Vec<(Range<usize>, HighlightKind)>) {
    let total_lines = doc.len_lines();
    let start_line = range.start.min(total_lines);
    let end_line = range.end.min(total_lines);
    if start_line >= end_line {
        return (String::new(), String::new(), Vec::new());
    }

    let line_count = end_line - start_line;
    let digits = EditorView::gutter_digits(total_lines);
    let mut gutter = String::with_capacity(line_count * (digits + 1));
    let mut body = String::with_capacity(line_count * 32);
    let mut line_lengths = Vec::with_capacity(line_count);

    for (idx, line_idx) in (start_line..end_line).enumerate() {
        if idx > 0 {
            gutter.push('\n');
            body.push('\n');
        }
        use std::fmt::Write as _;
        let _ = write!(gutter, "{:>width$}", line_idx + 1, width = digits);
        let before = body.len();
        doc.append_line_prefix(line_idx, max_cols, &mut body);
        line_lengths.push(body.len() - before);
    }

    if body.is_empty() {
        return (gutter, body, Vec::new());
    }

    let per_line = highlighter.highlight_line_spans_capped(doc, start_line..end_line, max_cols);
    let mut spans = Vec::with_capacity(line_count * 4);
    let mut offset = 0usize;

    for (idx, &line_len) in line_lengths.iter().enumerate() {
        if idx > 0 {
            spans.push((offset..offset + 1, HighlightKind::Variable));
            offset += 1;
        }
        if line_len > 0 {
            if let Some(line_spans) = per_line.get(idx)
                && !line_spans.is_empty()
            {
                for (r, kind) in line_spans {
                    spans.push((offset + r.start..offset + r.end, *kind));
                }
            } else {
                spans.push((offset..offset + line_len, HighlightKind::Variable));
            }
            offset += line_len;
        }
    }

    (gutter, body, spans)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapLineEntry {
    pub first_visual_row: usize,
    /// Char-column ranges within this logical line, one per visual row.
    pub rows: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapLayout {
    pub entries: Vec<WrapLineEntry>,
    pub total_visual_rows: usize,
}

impl WrapLayout {
    /// Maps `(line_offset, col_chars)` (where `line_offset = line - shaped_range.start`)
    /// to `(visual_row, local_col_chars)`.
    pub fn map_col(&self, line_offset: usize, col_chars: usize) -> (usize, usize) {
        let Some(entry) = self.entries.get(line_offset) else {
            return (line_offset, col_chars);
        };
        for (i, r) in entry.rows.iter().enumerate() {
            let is_last = i + 1 == entry.rows.len();
            if col_chars < r.end || is_last {
                let local = col_chars.saturating_sub(r.start).min(r.end - r.start);
                return (entry.first_visual_row + i, local);
            }
        }
        (entry.first_visual_row, 0)
    }

    /// Maps a char-column span `(col_start..col_end)` within a logical line to one or more
    /// visual row segments `(visual_row, local_col_start, local_col_end)`.
    pub fn map_span(
        &self,
        line_offset: usize,
        col_start: usize,
        col_end: usize,
    ) -> Vec<(usize, usize, usize)> {
        let Some(entry) = self.entries.get(line_offset) else {
            return vec![(line_offset, col_start, col_end)];
        };
        if col_end <= col_start {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, r) in entry.rows.iter().enumerate() {
            let seg_start = col_start.max(r.start);
            let seg_end = col_end.min(r.end);
            if seg_end > seg_start {
                out.push((
                    entry.first_visual_row + i,
                    seg_start - r.start,
                    seg_end - r.start,
                ));
            }
        }
        out
    }

    /// Returns the visual row index of the first row for a logical line offset.
    pub fn first_visual_row(&self, line_offset: usize) -> usize {
        self.entries
            .get(line_offset)
            .map_or(line_offset, |e| e.first_visual_row)
    }

    /// Returns the byte offset within a visual row's slice of `line_text`.
    pub fn row_byte_slice<'a>(
        &self,
        line_text: &'a str,
        line_offset: usize,
        visual_row: usize,
    ) -> &'a str {
        let Some(entry) = self.entries.get(line_offset) else {
            return line_text;
        };
        let sub_idx = visual_row.saturating_sub(entry.first_visual_row);
        let Some(r) = entry.rows.get(sub_idx) else {
            return "";
        };
        let start_b = line_local_byte_offset(line_text, r.start);
        let end_b = line_local_byte_offset(line_text, r.end);
        &line_text[start_b..end_b]
    }
}

/// Computes the maximum number of monospace character columns that fit inside `pane`.
pub fn wrap_cols_for_pane(pane: &PaneRect, scale: f32, cell_w_logical: f32) -> usize {
    let pane_right_x = pane.editor[0] + pane.editor[2];
    let editor_logical_w = ((pane_right_x - pane.text_origin_x_px).max(1.0)) / scale.max(0.1);
    (editor_logical_w / cell_w_logical.max(1.0))
        .floor()
        .max(1.0) as usize
}

/// Splits a single line (without trailing newline) into deterministic char-column ranges
/// of at most `max_cols` characters each, preferring whitespace word boundaries and falling
/// back to hard glyph breaks when a single word exceeds `max_cols`.
pub fn wrap_line_char_ranges(line: &str, max_cols: usize) -> Vec<Range<usize>> {
    let limit = max_cols.max(1);
    if line.is_empty() {
        return std::iter::once(0..0).collect();
    }
    // Fast path: avoid allocating a Vec<char> when the line fits in one visual row.
    if line.len() <= limit {
        return std::iter::once(0..line.chars().count()).collect();
    }
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= limit {
        return std::iter::once(0..chars.len()).collect();
    }

    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let remaining = chars.len() - start;
        if remaining <= limit {
            ranges.push(start..chars.len());
            break;
        }
        let hard_end = start + limit;
        // Prefer breaking right after the last whitespace inside [start + 1 ..= hard_end].
        let mut break_at = None;
        for i in (start + 1..=hard_end).rev() {
            if chars[i - 1].is_whitespace() {
                break_at = Some(i);
                break;
            }
        }
        let end = break_at.unwrap_or(hard_end);
        ranges.push(start..end);
        start = end;
    }
    ranges
}

/// Like [`build_visible_rich_spans`], but wraps each logical line at `max_wrap_cols`
/// so gutter lines, body text, syntax spans, selections, and carets share identical visual rows.
pub fn build_visible_rich_spans_wrapped(
    doc: &Document,
    range: Range<usize>,
    highlighter: &mut SyntaxHighlighter,
    max_wrap_cols: usize,
) -> (
    String,
    String,
    Vec<(Range<usize>, HighlightKind)>,
    WrapLayout,
) {
    let total_lines = doc.len_lines();
    let start_line = range.start.min(total_lines);
    let end_line = range.end.min(total_lines);
    if start_line >= end_line {
        return (
            String::new(),
            String::new(),
            Vec::new(),
            WrapLayout {
                entries: Vec::new(),
                total_visual_rows: 0,
            },
        );
    }

    let line_count = end_line - start_line;
    let digits = EditorView::gutter_digits(total_lines);
    let per_line_spans =
        highlighter.highlight_line_spans_capped(doc, start_line..end_line, usize::MAX);

    let mut gutter = String::with_capacity(line_count * (digits + 2));
    let mut body = String::with_capacity(line_count * 40);
    let mut spans: Vec<(Range<usize>, HighlightKind)> = Vec::with_capacity(line_count * 6);
    let mut entries = Vec::with_capacity(line_count);
    let mut visual_row = 0usize;

    for (idx, line_idx) in (start_line..end_line).enumerate() {
        let line_text = doc.line_str(line_idx).unwrap_or_default();
        let row_ranges = wrap_line_char_ranges(&line_text, max_wrap_cols);
        let first_visual_row = visual_row;
        let line_spans = per_line_spans.get(idx).map(Vec::as_slice).unwrap_or(&[]);

        // Walk byte offsets and syntax spans monotonically across visual rows of this line.
        let mut cur_char = 0usize;
        let mut cur_byte = 0usize;
        let mut span_cursor = 0usize;

        for (sub_idx, r) in row_ranges.iter().enumerate() {
            if visual_row > 0 {
                gutter.push('\n');
                body.push('\n');
                let nl_pos = body.len() - 1;
                spans.push((nl_pos..body.len(), HighlightKind::Variable));
            }
            use std::fmt::Write as _;
            if sub_idx == 0 {
                let _ = write!(gutter, "{:>width$}", line_idx + 1, width = digits);
            } else {
                let _ = write!(gutter, "{:>width$}", "", width = digits);
            }

            let byte_start = if r.start >= cur_char {
                let adv = line_local_byte_offset(&line_text[cur_byte..], r.start - cur_char);
                cur_char = r.start;
                cur_byte += adv;
                cur_byte
            } else {
                line_local_byte_offset(&line_text, r.start)
            };
            let byte_end = if r.end >= cur_char {
                let adv = line_local_byte_offset(&line_text[cur_byte..], r.end - cur_char);
                cur_char = r.end;
                cur_byte += adv;
                cur_byte
            } else {
                line_local_byte_offset(&line_text, r.end)
            };
            let slice = &line_text[byte_start..byte_end];
            let out_offset = body.len();
            body.push_str(slice);

            if !slice.is_empty() {
                while span_cursor < line_spans.len() && line_spans[span_cursor].0.end <= byte_start
                {
                    span_cursor += 1;
                }
                let mut pushed_any = false;
                let mut i = span_cursor;
                while i < line_spans.len() {
                    let (sr, kind) = &line_spans[i];
                    if sr.start >= byte_end {
                        break;
                    }
                    let cs = sr.start.max(byte_start);
                    let ce = sr.end.min(byte_end);
                    if ce > cs {
                        spans.push((
                            out_offset + (cs - byte_start)..out_offset + (ce - byte_start),
                            *kind,
                        ));
                        pushed_any = true;
                    }
                    i += 1;
                }
                if !pushed_any {
                    spans.push((
                        out_offset..out_offset + slice.len(),
                        HighlightKind::Variable,
                    ));
                }
            }
            visual_row += 1;
        }

        entries.push(WrapLineEntry {
            first_visual_row,
            rows: row_ranges,
        });
    }

    (
        gutter,
        body,
        spans,
        WrapLayout {
            entries,
            total_visual_rows: visual_row,
        },
    )
}

pub fn line_local_byte_offset(line_text: &str, col_chars: usize) -> usize {
    if col_chars == 0 {
        return 0;
    }
    line_text
        .char_indices()
        .nth(col_chars)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(line_text.len())
}

pub use lumen_lsp::LspStatus;

pub fn format_status_bar(doc: &Document) -> String {
    let (line, col) = doc.line_col();
    format!(
        "LUMEN | {} | {} | Ln {}, Col {} | UTF-8",
        doc.file_name(),
        doc.language().display_name(),
        line + 1,
        col + 1
    )
}

pub fn format_status_bar_with_lsp(
    doc: &Document,
    lsp_status: &LspStatus,
    fallback_diag: Option<&str>,
) -> String {
    let base = format!("{} | {}", format_status_bar(doc), lsp_status.label());
    if let Some(msg) = fallback_diag {
        let sanitized = sanitize_single_line_message(msg);
        if !sanitized.is_empty() {
            return format!("{base} | {sanitized}");
        }
    }
    base
}

pub fn format_status_bar_full(
    doc: &Document,
    git_branch: Option<&str>,
    lsp_status: &LspStatus,
    fallback_diag: Option<&str>,
) -> String {
    let branch = git_branch
        .map(sanitize_single_line_message)
        .filter(|b| !b.is_empty());
    let Some(branch) = branch else {
        return format_status_bar_with_lsp(doc, lsp_status, fallback_diag);
    };

    let (line, col) = doc.line_col();
    let base = format!(
        "LUMEN | {} | {} | {} | Ln {}, Col {} | UTF-8 | {}",
        branch,
        doc.file_name(),
        doc.language().display_name(),
        line + 1,
        col + 1,
        lsp_status.label()
    );
    if let Some(msg) = fallback_diag {
        let sanitized = sanitize_single_line_message(msg);
        if !sanitized.is_empty() {
            return format!("{base} | {sanitized}");
        }
    }
    base
}

pub fn format_diff_summary(added: usize, modified: usize, deleted: usize) -> Option<String> {
    let mut parts = Vec::with_capacity(3);
    if added > 0 {
        parts.push(format!("+{added}"));
    }
    if modified > 0 {
        parts.push(format!("~{modified}"));
    }
    if deleted > 0 {
        parts.push(format!("-{deleted}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

pub fn format_status_bar_with_git_diff(
    doc: &Document,
    git_branch: Option<&str>,
    diff_counts: Option<(usize, usize, usize)>,
    lsp_status: &LspStatus,
    fallback_diag: Option<&str>,
) -> String {
    let branch = git_branch
        .map(sanitize_single_line_message)
        .filter(|b| !b.is_empty());
    let Some(branch) = branch else {
        return format_status_bar_with_lsp(doc, lsp_status, fallback_diag);
    };

    let git_segment = match diff_counts.and_then(|(a, m, d)| format_diff_summary(a, m, d)) {
        Some(summary) => format!("{branch} {summary}"),
        None => branch,
    };

    let (line, col) = doc.line_col();
    let base = format!(
        "LUMEN | {} | {} | {} | Ln {}, Col {} | UTF-8 | {}",
        git_segment,
        doc.file_name(),
        doc.language().display_name(),
        line + 1,
        col + 1,
        lsp_status.label()
    );
    if let Some(msg) = fallback_diag {
        let sanitized = sanitize_single_line_message(msg);
        if !sanitized.is_empty() {
            return format!("{base} | {sanitized}");
        }
    }
    base
}

pub fn format_status_bar_with_git_diff_ex(
    doc: &Document,
    git_branch: Option<&str>,
    diff_counts: Option<(usize, usize, usize)>,
    lsp_status: &LspStatus,
    fallback_diag: Option<&str>,
) -> String {
    let branch = git_branch
        .map(sanitize_single_line_message)
        .filter(|b| !b.is_empty());
    let (line, col) = doc.line_col();
    let eol = doc.line_ending().label();
    let enc = doc.encoding().short_label();
    let base = if let Some(branch) = branch {
        let git_segment = match diff_counts.and_then(|(a, m, d)| format_diff_summary(a, m, d)) {
            Some(summary) => format!("{branch} {summary}"),
            None => branch,
        };
        format!(
            "LUMEN | {git_segment} | {} | {} | Ln {}, Col {} | {eol} | {enc} | {}",
            doc.file_name(),
            doc.language().display_name(),
            line + 1,
            col + 1,
            lsp_status.label()
        )
    } else {
        format!(
            "LUMEN | {} | {} | Ln {}, Col {} | {eol} | {enc} | {}",
            doc.file_name(),
            doc.language().display_name(),
            line + 1,
            col + 1,
            lsp_status.label()
        )
    };
    if let Some(msg) = fallback_diag {
        let sanitized = sanitize_single_line_message(msg);
        if !sanitized.is_empty() {
            return format!("{base} | {sanitized}");
        }
    }
    base
}

pub fn sanitize_single_line_message(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let mut in_control_ws = false;
    for ch in msg.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            if !in_control_ws {
                out.push(' ');
                in_control_ws = true;
            }
        } else {
            in_control_ws = false;
            out.push(ch);
        }
    }
    out.trim().to_string()
}

pub fn compute_underline_rect_px(
    view: &EditorView,
    line: usize,
    start_advance_logical: f32,
    end_advance_logical: f32,
    total_lines: usize,
) -> Option<[f32; 4]> {
    let metrics = view.metrics(total_lines);
    if metrics.panes_bottom_y_px <= metrics.editor_top_y_px
        || metrics.screen_w_px <= metrics.text_origin_x_px
    {
        return None;
    }
    if !start_advance_logical.is_finite() || !end_advance_logical.is_finite() {
        return None;
    }

    let scale = metrics.scale_factor;
    let line_height = view.line_height_logical();
    let cell_w = view.mono_cell_width_logical();
    let line_top_px = metrics.editor_top_y_px
        + (TOP_PAD_LOGICAL + line as f32 * line_height - view.scroll_y_logical()) * scale;
    let h_px = (2.0 * scale).max(2.0).round();
    let y_unclipped = line_top_px + line_height * scale - h_px;

    let y_start = y_unclipped.max(metrics.editor_top_y_px);
    let y_end = (y_unclipped + h_px).min(metrics.panes_bottom_y_px);
    if y_end <= y_start {
        return None;
    }

    let start_adv = start_advance_logical.max(0.0);
    let end_adv = end_advance_logical.max(start_adv);
    let span_logical = (end_adv - start_adv).max(cell_w);
    let x_unclipped = metrics.text_origin_x_px + start_adv * scale;
    let w_unclipped = span_logical * scale;

    let x_start = x_unclipped.max(metrics.text_origin_x_px);
    let x_end = (x_unclipped + w_unclipped).min(metrics.screen_w_px);
    if x_end <= x_start {
        return None;
    }

    Some([x_start, y_start, x_end - x_start, y_end - y_start])
}

pub fn compute_highlight_rect_px(
    view: &EditorView,
    line: usize,
    start_advance_logical: f32,
    end_advance_logical: f32,
    total_lines: usize,
) -> Option<[f32; 4]> {
    let metrics = view.metrics(total_lines);
    if metrics.panes_bottom_y_px <= metrics.editor_top_y_px
        || metrics.screen_w_px <= metrics.text_origin_x_px
    {
        return None;
    }
    if !start_advance_logical.is_finite() || !end_advance_logical.is_finite() {
        return None;
    }

    let scale = metrics.scale_factor;
    let line_height = view.line_height_logical();
    let y_unclipped = metrics.editor_top_y_px
        + (TOP_PAD_LOGICAL + line as f32 * line_height - view.scroll_y_logical()) * scale;
    let h_unclipped = line_height * scale;

    let y_start = y_unclipped.max(metrics.editor_top_y_px);
    let y_end = (y_unclipped + h_unclipped).min(metrics.panes_bottom_y_px);
    if y_end <= y_start {
        return None;
    }

    let start_adv = start_advance_logical.max(0.0);
    let end_adv = end_advance_logical.max(start_adv);
    if end_adv <= start_adv {
        return None;
    }
    let x_unclipped = metrics.text_origin_x_px + start_adv * scale;
    let w_unclipped = (end_adv - start_adv) * scale;

    let x_start = x_unclipped.max(metrics.text_origin_x_px);
    let x_end = (x_unclipped + w_unclipped).min(metrics.screen_w_px);
    if x_end <= x_start {
        return None;
    }

    Some([x_start, y_start, x_end - x_start, y_end - y_start])
}

pub fn compute_underline_rect_px_in_pane(
    view: &EditorView,
    pane: &PaneRect,
    scroll_y: f32,
    line: usize,
    start_advance_logical: f32,
    end_advance_logical: f32,
) -> Option<[f32; 4]> {
    compute_underline_rect_px_in_pane_scrolled(
        view,
        pane,
        scroll_y,
        0.0,
        line,
        start_advance_logical,
        end_advance_logical,
    )
}

pub fn compute_underline_rect_px_in_pane_scrolled(
    view: &EditorView,
    pane: &PaneRect,
    scroll_y: f32,
    scroll_x: f32,
    line: usize,
    start_advance_logical: f32,
    end_advance_logical: f32,
) -> Option<[f32; 4]> {
    let pane_right_x = pane.editor[0] + pane.editor[2];
    if pane.editor_bottom_y_px <= pane.editor_top_y_px || pane_right_x <= pane.text_origin_x_px {
        return None;
    }
    if !start_advance_logical.is_finite() || !end_advance_logical.is_finite() {
        return None;
    }

    let scale = view.scale_factor_f32();
    let sy = if scroll_y.is_finite() { scroll_y } else { 0.0 };
    let sx = if scroll_x.is_finite() {
        scroll_x.max(0.0)
    } else {
        0.0
    };
    let line_height = view.line_height_logical();
    let cell_w = view.mono_cell_width_logical();
    let line_top_px =
        pane.editor_top_y_px + (TOP_PAD_LOGICAL + line as f32 * line_height - sy) * scale;
    let h_px = (2.0 * scale).max(2.0).round();
    let y_unclipped = line_top_px + line_height * scale - h_px;

    let y_start = y_unclipped.max(pane.editor_top_y_px);
    let y_end = (y_unclipped + h_px).min(pane.editor_bottom_y_px);
    if y_end <= y_start {
        return None;
    }

    let start_adv = start_advance_logical.max(0.0);
    let end_adv = end_advance_logical.max(start_adv);
    let span_logical = (end_adv - start_adv).max(cell_w);
    let x_unclipped = pane.text_origin_x_px + (start_adv - sx) * scale;
    let w_unclipped = span_logical * scale;

    let clip_left = pane.editor[0].max(0.0);
    let x_start = x_unclipped.max(clip_left);
    let x_end = (x_unclipped + w_unclipped).min(pane_right_x);
    if x_end <= x_start {
        return None;
    }

    Some([x_start, y_start, x_end - x_start, y_end - y_start])
}

pub fn compute_highlight_rect_px_in_pane(
    view: &EditorView,
    pane: &PaneRect,
    scroll_y: f32,
    line: usize,
    start_advance_logical: f32,
    end_advance_logical: f32,
) -> Option<[f32; 4]> {
    compute_highlight_rect_px_in_pane_scrolled(
        view,
        pane,
        scroll_y,
        0.0,
        line,
        start_advance_logical,
        end_advance_logical,
    )
}

pub fn compute_highlight_rect_px_in_pane_scrolled(
    view: &EditorView,
    pane: &PaneRect,
    scroll_y: f32,
    scroll_x: f32,
    line: usize,
    start_advance_logical: f32,
    end_advance_logical: f32,
) -> Option<[f32; 4]> {
    let pane_right_x = pane.editor[0] + pane.editor[2];
    if pane.editor_bottom_y_px <= pane.editor_top_y_px || pane_right_x <= pane.text_origin_x_px {
        return None;
    }
    if !start_advance_logical.is_finite() || !end_advance_logical.is_finite() {
        return None;
    }

    let scale = view.scale_factor_f32();
    let sy = if scroll_y.is_finite() { scroll_y } else { 0.0 };
    let sx = if scroll_x.is_finite() {
        scroll_x.max(0.0)
    } else {
        0.0
    };
    let line_height = view.line_height_logical();
    let y_unclipped =
        pane.editor_top_y_px + (TOP_PAD_LOGICAL + line as f32 * line_height - sy) * scale;
    let h_unclipped = line_height * scale;

    let y_start = y_unclipped.max(pane.editor_top_y_px);
    let y_end = (y_unclipped + h_unclipped).min(pane.editor_bottom_y_px);
    if y_end <= y_start {
        return None;
    }

    let start_adv = start_advance_logical.max(0.0);
    let end_adv = end_advance_logical.max(start_adv);
    if end_adv <= start_adv {
        return None;
    }
    let x_unclipped = pane.text_origin_x_px + (start_adv - sx) * scale;
    let w_unclipped = (end_adv - start_adv) * scale;

    let clip_left = pane.editor[0].max(0.0);
    let x_start = x_unclipped.max(clip_left);
    let x_end = (x_unclipped + w_unclipped).min(pane_right_x);
    if x_end <= x_start {
        return None;
    }

    Some([x_start, y_start, x_end - x_start, y_end - y_start])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionLineSegment {
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub extends_past_eol: bool,
}

pub fn compute_selection_line_segments(
    doc: &Document,
    visible_range: Range<usize>,
) -> Vec<SelectionLineSegment> {
    compute_selection_line_segments_for_range(doc, doc.selection_range(), visible_range)
}

pub fn compute_selection_line_segments_for_range(
    doc: &Document,
    selection_range: Option<(usize, usize)>,
    visible_range: Range<usize>,
) -> Vec<SelectionLineSegment> {
    let Some((raw_a, raw_b)) = selection_range else {
        return Vec::new();
    };
    let doc_len = doc.len_chars();
    let sel_start = raw_a.min(raw_b).min(doc_len);
    let sel_end = raw_a.max(raw_b).min(doc_len);
    if sel_start == sel_end || visible_range.is_empty() {
        return Vec::new();
    }
    let start_line = doc.rope().char_to_line(sel_start);
    let end_line = doc.rope().char_to_line(sel_end);
    let range_start = visible_range.start.max(start_line);
    let range_end = visible_range.end.min(end_line + 1);
    if range_start >= range_end {
        return Vec::new();
    }

    let mut segments = Vec::with_capacity(range_end - range_start);
    for line in range_start..range_end {
        let line_start_char = doc.rope().line_to_char(line);
        let line_len = doc.line_len_chars(line);
        let col_start = if line == start_line {
            (sel_start - line_start_char).min(line_len)
        } else {
            0
        };
        let col_end = if line == end_line {
            (sel_end - line_start_char).min(line_len)
        } else {
            line_len
        };
        let extends_past_eol = line < end_line;
        if col_end > col_start || extends_past_eol {
            segments.push(SelectionLineSegment {
                line,
                col_start,
                col_end,
                extends_past_eol,
            });
        }
    }
    segments
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OccurrenceHighlight {
    pub line: usize,
    pub col_start: usize,
    pub col_end: usize,
}

const MAX_SELECTION_HIGHLIGHT_LEN_CHARS: usize = 256;

fn is_occurrence_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

pub fn compute_selection_occurrence_highlights(
    doc: &Document,
    selections: &[lumen_core::Selection],
    primary_index: usize,
    visible_range: Range<usize>,
) -> Vec<OccurrenceHighlight> {
    if visible_range.is_empty() || selections.is_empty() {
        return Vec::new();
    }
    let primary = selections[primary_index.min(selections.len() - 1)];
    if primary.is_empty() {
        return Vec::new();
    }
    let rope = doc.rope();
    let doc_len = doc.len_chars();
    let (raw_a, raw_b) = primary.range();
    let sel_start = raw_a.min(raw_b).min(doc_len);
    let sel_end = raw_a.max(raw_b).min(doc_len);
    if sel_start >= sel_end || sel_end - sel_start > MAX_SELECTION_HIGHLIGHT_LEN_CHARS {
        return Vec::new();
    }
    let needle = rope.slice(sel_start..sel_end).to_string();
    if needle.is_empty() || needle.contains(['\n', '\r']) || needle.chars().all(char::is_whitespace)
    {
        return Vec::new();
    }

    let needle_chars = needle.chars().count();
    let is_word_needle = needle.chars().all(is_occurrence_word_char);
    let whole_word = is_word_needle
        && (sel_start == 0 || !is_occurrence_word_char(rope.char(sel_start - 1)))
        && (sel_end >= doc_len || !is_occurrence_word_char(rope.char(sel_end)));

    let end_line = visible_range.end.min(doc.len_lines());
    let mut highlights = Vec::new();

    for line in visible_range.start..end_line {
        let Some(line_str) = doc.line_str(line) else {
            continue;
        };
        if line_str.len() < needle.len() {
            continue;
        }
        let line_start_char = rope.line_to_char(line);
        let mut byte_pos = 0usize;
        let mut char_pos = 0usize;

        while byte_pos <= line_str.len().saturating_sub(needle.len()) {
            let Some(rel) = line_str[byte_pos..].find(&needle) else {
                break;
            };
            let match_byte = byte_pos + rel;
            let col_start = char_pos + line_str[byte_pos..match_byte].chars().count();
            let col_end = col_start + needle_chars;
            let match_end_byte = match_byte + needle.len();

            let boundary_ok = if whole_word {
                let before_ok = line_str[..match_byte]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !is_occurrence_word_char(c));
                let after_ok = line_str[match_end_byte..]
                    .chars()
                    .next()
                    .is_none_or(|c| !is_occurrence_word_char(c));
                before_ok && after_ok
            } else {
                true
            };

            let match_char_start = line_start_char + col_start;
            let match_char_end = line_start_char + col_end;
            let overlaps_selection = selections.iter().any(|sel| {
                let (sa, sb) = sel.range();
                let s_start = sa.min(sb).min(doc_len);
                let s_end = sa.max(sb).min(doc_len);
                match_char_start < s_end && match_char_end > s_start
            });

            if boundary_ok && !overlaps_selection {
                highlights.push(OccurrenceHighlight {
                    line,
                    col_start,
                    col_end,
                });
                byte_pos = match_end_byte;
                char_pos = col_end;
            } else {
                let step_ch = line_str[match_byte..].chars().next();
                let step = step_ch.map_or(1, char::len_utf8);
                byte_pos = match_byte + step;
                char_pos = col_start + usize::from(step_ch.is_some());
            }
        }
    }

    highlights
}

pub fn virtual_text_fits_pane(
    pane: &PaneRect,
    scale_factor: f32,
    line_end_logical: f32,
    virtual_text_width_logical: f32,
) -> bool {
    if !line_end_logical.is_finite()
        || !virtual_text_width_logical.is_finite()
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
    {
        return false;
    }
    let pane_right_x = pane.editor[0] + pane.editor[2];
    let available_px = pane_right_x - pane.text_origin_x_px;
    if available_px <= 0.0 {
        return false;
    }
    let needed_px =
        (line_end_logical.max(0.0) + virtual_text_width_logical.max(0.0) + TEXT_PAD_X_LOGICAL)
            * scale_factor;
    needed_px <= available_px
}

pub fn virtual_text_fits_viewport(
    metrics: &LayoutMetrics,
    line_end_logical: f32,
    virtual_text_width_logical: f32,
) -> bool {
    if !line_end_logical.is_finite()
        || !virtual_text_width_logical.is_finite()
        || !metrics.scale_factor.is_finite()
        || metrics.scale_factor <= 0.0
    {
        return false;
    }
    let available_px = metrics.screen_w_px - metrics.text_origin_x_px;
    if available_px <= 0.0 {
        return false;
    }
    let needed_px =
        (line_end_logical.max(0.0) + virtual_text_width_logical.max(0.0) + TEXT_PAD_X_LOGICAL)
            * metrics.scale_factor;
    needed_px <= available_px
}

pub fn resolve_workspace_root(file_path: &Path) -> PathBuf {
    let abs = if file_path.is_relative() {
        match std::env::current_dir() {
            Ok(cwd) => clean_lexical_path(&cwd.join(file_path)),
            Err(_) => clean_lexical_path(file_path),
        }
    } else {
        clean_lexical_path(file_path)
    };

    let start_dir = if abs.is_dir() {
        abs
    } else {
        abs.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    };

    for ancestor in start_dir.ancestors() {
        let cargo_toml = ancestor.join("Cargo.toml");
        if cargo_toml.is_file()
            && let Ok(contents) = std::fs::read_to_string(&cargo_toml)
            && contents.contains("[workspace]")
        {
            return ancestor.to_path_buf();
        }
    }

    for ancestor in start_dir.ancestors() {
        if ancestor.join("Cargo.toml").is_file() || ancestor.join(".git").exists() {
            return ancestor.to_path_buf();
        }
    }

    if !start_dir.as_os_str().is_empty() {
        start_dir
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

fn clean_lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut normal_depth = 0usize;
    let mut has_root_or_prefix = false;

    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str());
                has_root_or_prefix = true;
            }
            Component::RootDir => {
                out.push(Component::RootDir.as_os_str());
                has_root_or_prefix = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !has_root_or_prefix {
                    out.push(Component::ParentDir.as_os_str());
                }
            }
            Component::Normal(part) => {
                out.push(part);
                normal_depth += 1;
            }
        }
    }

    out
}

fn sanitize_scale(scale: f64) -> f64 {
    if !scale.is_finite() || scale <= 0.0 {
        return 1.0;
    }
    let clamped = scale.clamp(0.1, 16.0);
    let as_f32 = clamped as f32;
    if !as_f32.is_finite() || as_f32 <= 0.0 {
        1.0
    } else {
        clamped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gutter_width_scales_with_line_digits() {
        assert_eq!(EditorView::gutter_digits(1), 3);
        assert_eq!(EditorView::gutter_digits(999), 3);
        assert_eq!(EditorView::gutter_digits(1000), 4);
        assert!(EditorView::gutter_width_logical(1000) > EditorView::gutter_width_logical(999));
    }

    #[test]
    fn scroll_clamping_and_visible_line_slicing() {
        let mut view = EditorView::new(800, 254, 1.0); // 28 tab + 200 editor + 26 status
        assert_eq!(view.visible_line_range(100), 0..10);

        view.scroll_by_logical(-50.0, 100);
        assert_eq!(view.scroll_y_logical(), 0.0);

        view.scroll_by_logical(10_000.0, 100);
        let max_scroll = view.max_scroll_logical(100);
        assert_eq!(view.scroll_y_logical(), max_scroll);
        assert_eq!(view.visible_line_range(100).end, 100);

        view.set_scroll_y_logical(f32::NAN, 100);
        assert_eq!(view.scroll_y_logical(), 0.0);
        view.set_scroll_y_logical(120.0, 100);
        assert_eq!(view.scroll_y_logical(), 120.0);
    }

    #[test]
    fn ensure_cursor_visible_tracks_above_and_below() {
        let mut view = EditorView::new(800, 254, 1.0); // 200px editor height
        view.ensure_cursor_visible(25, 100);
        assert!(view.scroll_y_logical() > 0.0);
        let range = view.visible_line_range(100);
        assert!(range.contains(&25));

        view.ensure_cursor_visible(0, 100);
        assert_eq!(view.scroll_y_logical(), 0.0);
    }

    #[test]
    fn caret_rect_clips_at_editor_bottom_and_respects_hidpi() {
        let view = EditorView::new(800, 226, 2.0); // scale=2.0 -> tab=56px, status=52px, editor=118px
        let rect = view.caret_rect_px(0, 10.0, 10).unwrap();
        assert_eq!(rect[1], 56.0 + TOP_PAD_LOGICAL * 2.0);
        assert_eq!(rect[2], 4.0); // 2px * 2.0 scale
        assert_eq!(rect[3], LINE_HEIGHT_LOGICAL * 2.0);

        // Offscreen line below status bar should return None.
        assert!(view.caret_rect_px(50, 0.0, 60).is_none());
    }

    #[test]
    fn status_bar_and_byte_offset_formatting() {
        let mut doc = Document::from_text("aé🦀\nbc");
        assert_eq!(
            format_status_bar(&doc),
            "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8"
        );
        doc.move_right();
        doc.move_right();
        assert_eq!(
            format_status_bar(&doc),
            "LUMEN | untitled | Plain Text | Ln 1, Col 3 | UTF-8"
        );

        let line = doc.line_str(0).unwrap();
        assert_eq!(line_local_byte_offset(&line, 0), 0);
        assert_eq!(line_local_byte_offset(&line, 1), 1); // 'a' = 1 byte
        assert_eq!(line_local_byte_offset(&line, 2), 3); // 'é' = 2 bytes
        assert_eq!(line_local_byte_offset(&line, 3), 7); // '🦀' = 4 bytes
    }

    #[test]
    fn buffered_range_and_rich_spans_cover_body_including_empty_lines() {
        assert_eq!(buffered_line_range(0..0, 50, SCROLL_BUFFER_LINES), 0..0);
        assert_eq!(buffered_line_range(10..20, 50, 8), 2..28);
        assert_eq!(buffered_line_range(2..10, 12, 8), 0..12);

        let empty_doc = Document::new();
        let mut hl = SyntaxHighlighter::new();
        let (_, body, spans) = build_visible_rich_spans(&empty_doc, 0..1, &mut hl);
        assert!(body.is_empty());
        assert!(spans.is_empty());

        let doc = Document::from_text_with_language(
            "fn main() {\r\n\r\n    let x = 1;\r\n}\r\n",
            lumen_core::Language::Rust,
        );
        let (_, body, spans) = build_visible_rich_spans(&doc, 0..5, &mut hl);
        assert_eq!(body, "fn main() {\n\n    let x = 1;\n}\n");
        let mut expected_pos = 0usize;
        for (r, _) in &spans {
            assert_eq!(r.start, expected_pos);
            assert!(r.start < r.end);
            assert!(body.is_char_boundary(r.start));
            assert!(body.is_char_boundary(r.end));
            expected_pos = r.end;
        }
        assert_eq!(expected_pos, body.len());
    }

    #[test]
    fn lsp_status_labels_and_status_bar_formatting() {
        assert_eq!(LspStatus::Off.label(), "LSP: off");
        assert_eq!(LspStatus::Starting.label(), "LSP: starting");
        assert_eq!(LspStatus::Ready { error_count: 0 }.label(), "LSP: ready");
        assert_eq!(LspStatus::Ready { error_count: 4 }.label(), "LSP: err (4)");
        assert_eq!(LspStatus::Error.label(), "LSP: err");

        let doc = Document::from_text("fn main() {}");
        assert_eq!(
            format_status_bar_with_lsp(&doc, &LspStatus::Off, None),
            "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8 | LSP: off"
        );
        assert_eq!(
            format_status_bar_with_lsp(
                &doc,
                &LspStatus::Ready { error_count: 2 },
                Some("  expected `;`\r\n\tfound `}`  ")
            ),
            "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8 | LSP: err (2) | expected `;` found `}`"
        );
        assert_eq!(
            format_status_bar_with_lsp(&doc, &LspStatus::Error, Some("  \n\t  ")),
            "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8 | LSP: err"
        );
        assert_eq!(
            format_status_bar_full(
                &doc,
                Some("main"),
                &LspStatus::Ready { error_count: 0 },
                None
            ),
            "LUMEN | main | untitled | Plain Text | Ln 1, Col 1 | UTF-8 | LSP: ready"
        );
        assert_eq!(
            format_status_bar_full(&doc, None, &LspStatus::Off, None),
            "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8 | LSP: off"
        );
        assert_eq!(
            format_status_bar_full(&doc, Some("   "), &LspStatus::Off, None),
            "LUMEN | untitled | Plain Text | Ln 1, Col 1 | UTF-8 | LSP: off"
        );
    }

    #[test]
    fn center_on_line_clamps_top_middle_and_bottom() {
        let mut view = EditorView::new(800, 254, 1.0); // 28 tab + 200 editor + 26 status
        view.center_on_line(0, 100);
        assert_eq!(view.scroll_y_logical(), 0.0);

        view.center_on_line(50, 100);
        let expected_mid = TOP_PAD_LOGICAL + 50.5 * LINE_HEIGHT_LOGICAL - 100.0;
        assert!((view.scroll_y_logical() - expected_mid).abs() < 1e-4);
        assert!(view.visible_line_range(100).contains(&50));

        view.center_on_line(99, 100);
        assert_eq!(view.scroll_y_logical(), view.max_scroll_logical(100));
        assert!(view.visible_line_range(100).contains(&99));
    }

    #[test]
    fn underline_rect_and_virtual_text_viewport_helpers() {
        let mut view = EditorView::new(800, 226, 2.0); // scale=2.0, tab=56px, status=52px, editor_bottom=174px
        let metrics = view.metrics(20);
        assert_eq!(metrics.tab_bar_h_px, 56.0);
        assert_eq!(metrics.editor_top_y_px, 56.0);

        let rect = compute_underline_rect_px(&view, 0, 10.0, 30.0, 20).unwrap();
        assert_eq!(rect[0], metrics.text_origin_x_px + 20.0);
        assert_eq!(rect[2], 40.0);
        assert_eq!(rect[3], 4.0); // (2.0 * 2.0).round()
        assert_eq!(
            rect[1],
            metrics.editor_top_y_px + TOP_PAD_LOGICAL * 2.0 + LINE_HEIGHT_LOGICAL * 2.0 - 4.0
        );

        let hl_rect = compute_highlight_rect_px(&view, 0, 10.0, 30.0, 20).unwrap();
        assert_eq!(hl_rect[0], metrics.text_origin_x_px + 20.0);
        assert_eq!(hl_rect[1], metrics.editor_top_y_px + TOP_PAD_LOGICAL * 2.0);
        assert_eq!(hl_rect[2], 40.0);
        assert_eq!(hl_rect[3], LINE_HEIGHT_LOGICAL * 2.0);

        // Zero-width EOL diagnostic still gets 1-cell minimum width.
        let min_rect = compute_underline_rect_px(&view, 0, 10.0, 10.0, 20).unwrap();
        assert!((min_rect[2] - MONO_CELL_WIDTH_LOGICAL * 2.0).abs() < 1e-4);

        // Offscreen horizontally or vertically returns None.
        assert!(compute_underline_rect_px(&view, 0, 5000.0, 5010.0, 20).is_none());
        assert!(compute_underline_rect_px(&view, 15, 0.0, 10.0, 20).is_none());
        assert!(compute_highlight_rect_px(&view, 0, 5000.0, 5010.0, 20).is_none());
        assert!(compute_highlight_rect_px(&view, 15, 0.0, 10.0, 20).is_none());

        view.scroll_by_logical(100.0, 20);
        assert!(compute_underline_rect_px(&view, 0, 0.0, 10.0, 20).is_none());
        assert!(compute_highlight_rect_px(&view, 0, 0.0, 10.0, 20).is_none());

        // Virtual text viewport fit vs overflow.
        let view_1x = EditorView::new(400, 254, 1.0);
        let m1 = view_1x.metrics(10);
        assert!(virtual_text_fits_viewport(&m1, 50.0, 100.0));
        assert!(!virtual_text_fits_viewport(&m1, 200.0, 200.0));
    }

    #[test]
    fn resolve_workspace_root_walks_ancestors_correctly() {
        let base =
            std::env::temp_dir().join(format!("lumen_ui_ws_root_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws_root = base.join("ws");
        let crate_dir = ws_root.join("crates/sub");
        let src_dir = crate_dir.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            ws_root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/sub\"]\n",
        )
        .unwrap();
        std::fs::write(crate_dir.join("Cargo.toml"), "[package]\nname = \"sub\"\n").unwrap();
        let file = src_dir.join("lib.rs");
        std::fs::write(&file, "").unwrap();

        assert_eq!(resolve_workspace_root(&file), ws_root);

        // Without [workspace], falls back to nearest crate Cargo.toml.
        std::fs::write(ws_root.join("Cargo.toml"), "[package]\nname = \"other\"\n").unwrap();
        assert_eq!(resolve_workspace_root(&file), crate_dir);

        // Without Cargo.toml anywhere, falls back to .git, then parent dir.
        std::fs::remove_file(crate_dir.join("Cargo.toml")).unwrap();
        std::fs::remove_file(ws_root.join("Cargo.toml")).unwrap();
        std::fs::create_dir_all(ws_root.join(".git")).unwrap();
        assert_eq!(resolve_workspace_root(&file), ws_root);

        std::fs::remove_dir_all(ws_root.join(".git")).unwrap();
        assert_eq!(resolve_workspace_root(&file), src_dir);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn word_wrap_line_ranges_and_layout_mapping() {
        assert_eq!(wrap_line_char_ranges("", 10), vec![0..0]);
        assert_eq!(wrap_line_char_ranges("hello", 10), vec![0..5]);
        // Breaks at whitespace boundary.
        assert_eq!(
            wrap_line_char_ranges("hello world foo", 11),
            vec![0..6, 6..15]
        );
        // Hard-breaks single long word exceeding limit.
        assert_eq!(
            wrap_line_char_ranges("abcdefghij", 4),
            vec![0..4, 4..8, 8..10]
        );
        // UTF-8 safe char-column wrapping.
        assert_eq!(wrap_line_char_ranges("αβγδεζη", 3), vec![0..3, 3..6, 6..7]);

        let layout = WrapLayout {
            entries: vec![
                WrapLineEntry {
                    first_visual_row: 0,
                    rows: vec![0..6, 6..12],
                },
                WrapLineEntry {
                    first_visual_row: 2,
                    rows: std::iter::once(0..5).collect(),
                },
            ],
            total_visual_rows: 3,
        };
        assert_eq!(layout.map_col(0, 3), (0, 3));
        assert_eq!(layout.map_col(0, 6), (1, 0));
        assert_eq!(layout.map_col(0, 11), (1, 5));
        assert_eq!(layout.map_col(1, 2), (2, 2));
        assert_eq!(layout.map_span(0, 4, 9), vec![(0, 4, 6), (1, 0, 3)]);
    }

    #[test]
    fn editor_scrollbar_hidden_without_overflow_and_positions_thumb() {
        let editor = [40.0, 28.0, 600.0, 200.0];
        assert!(EditorScrollbarLayout::compute(editor, 0.0, 0.0, 1.0).is_none());
        assert!(EditorScrollbarLayout::compute(editor, 0.0, -5.0, 1.0).is_none());
        assert!(EditorScrollbarLayout::compute([0.0, 0.0, 6.0, 200.0], 0.0, 400.0, 1.0).is_none());
        assert!(EditorScrollbarLayout::track_rect(editor, 1.0).is_some());

        let top = EditorScrollbarLayout::compute(editor, 0.0, 800.0, 1.0).unwrap();
        let mid = EditorScrollbarLayout::compute(editor, 400.0, 800.0, 1.0).unwrap();
        let bot = EditorScrollbarLayout::compute(editor, 800.0, 800.0, 1.0).unwrap();
        assert!(top.thumb_rect_px[1] < mid.thumb_rect_px[1]);
        assert!(mid.thumb_rect_px[1] < bot.thumb_rect_px[1]);
        assert!((top.thumb_rect_px[1] - top.track_rect_px[1]).abs() < 1e-4);
        assert!(
            ((bot.thumb_rect_px[1] + bot.thumb_rect_px[3])
                - (bot.track_rect_px[1] + bot.track_rect_px[3]))
                .abs()
                < 1e-4
        );

        let cx = top.thumb_rect_px[0] + 2.0;
        assert!(top.hit_test_track(cx, top.thumb_rect_px[1] + 2.0));
        assert!(top.hit_test_thumb(cx, top.thumb_rect_px[1] + 2.0));
        assert!(!top.hit_test_thumb(cx, bot.thumb_rect_px[1] + 2.0));
        assert!(!top.hit_test_track(editor[0] + 10.0, editor[1] + 10.0));

        assert!((mid.scroll_y_for_thumb_top(top.track_rect_px[1]) - 0.0).abs() < 1e-3);
        let max_top = bot.track_rect_px[1] + bot.track_rect_px[3] - bot.thumb_rect_px[3];
        assert!((mid.scroll_y_for_thumb_top(max_top) - 800.0).abs() < 1e-3);
        assert!(
            (mid.scroll_y_for_click(mid.thumb_rect_px[1] + mid.thumb_rect_px[3] * 0.5) - 400.0)
                .abs()
                < 1e-3
        );
    }

    #[test]
    fn editor_hscrollbar_hidden_without_overflow_and_positions_thumb() {
        let editor = [40.0, 28.0, 600.0, 200.0];
        assert!(EditorHScrollbarLayout::compute(editor, 0.0, 0.0, 1.0).is_none());
        assert!(EditorHScrollbarLayout::compute(editor, 0.0, -5.0, 1.0).is_none());
        assert!(
            EditorHScrollbarLayout::compute([0.0, 0.0, 20.0, 200.0], 0.0, 400.0, 1.0).is_none()
        );

        let left = EditorHScrollbarLayout::compute(editor, 0.0, 800.0, 1.0).unwrap();
        let mid = EditorHScrollbarLayout::compute(editor, 400.0, 800.0, 1.0).unwrap();
        let right = EditorHScrollbarLayout::compute(editor, 800.0, 800.0, 1.0).unwrap();
        assert!(left.thumb_rect_px[0] < mid.thumb_rect_px[0]);
        assert!(mid.thumb_rect_px[0] < right.thumb_rect_px[0]);
        assert!((left.thumb_rect_px[0] - left.track_rect_px[0]).abs() < 1e-4);
        assert!(
            ((right.thumb_rect_px[0] + right.thumb_rect_px[2])
                - (right.track_rect_px[0] + right.track_rect_px[2]))
                .abs()
                < 1e-4
        );

        let cy = left.thumb_rect_px[1] + 2.0;
        assert!(left.hit_test_track(left.thumb_rect_px[0] + 2.0, cy));
        assert!(left.hit_test_thumb(left.thumb_rect_px[0] + 2.0, cy));
        assert!(!left.hit_test_thumb(right.thumb_rect_px[0] + 2.0, cy));
        assert!(!left.hit_test_track(editor[0] + 10.0, editor[1] + 10.0));

        assert!((mid.scroll_x_for_thumb_left(left.track_rect_px[0]) - 0.0).abs() < 1e-3);
        let max_left = right.track_rect_px[0] + right.track_rect_px[2] - right.thumb_rect_px[2];
        assert!((mid.scroll_x_for_thumb_left(max_left) - 800.0).abs() < 1e-3);
        assert!(
            (mid.scroll_x_for_click(mid.thumb_rect_px[0] + mid.thumb_rect_px[2] * 0.5) - 400.0)
                .abs()
                < 1e-3
        );

        let no_hsb_bounds = editor_text_clip_bounds_px(editor, false, 1.0);
        let with_hsb_bounds = editor_text_clip_bounds_px(editor, true, 1.0);
        let v_track = EditorScrollbarLayout::track_rect(editor, 1.0).unwrap();
        let h_track = EditorHScrollbarLayout::track_rect(editor, 1.0).unwrap();
        assert_eq!(no_hsb_bounds[2], (v_track[0] - 2.0).round() as i32);
        assert_eq!(no_hsb_bounds[3], (editor[1] + editor[3]).round() as i32);
        assert_eq!(with_hsb_bounds[2], (v_track[0] - 2.0).round() as i32);
        assert_eq!(with_hsb_bounds[3], (h_track[1] - 2.0).round() as i32);
    }

    #[test]
    fn drag_auto_scroll_delta_direction_speed_and_bounds() {
        let rect = [100.0, 50.0, 400.0, 300.0];
        assert_eq!(
            compute_drag_auto_scroll_delta(rect, 200.0, 150.0, 1.0, 20.0),
            (0.0, 0.0)
        );
        assert_eq!(
            compute_drag_auto_scroll_delta(rect, 100.0, 50.0, 1.0, 20.0),
            (0.0, 0.0)
        );
        assert_eq!(
            compute_drag_auto_scroll_delta(rect, 500.0, 350.0, 1.0, 20.0),
            (0.0, 0.0)
        );
        assert_eq!(
            compute_drag_auto_scroll_delta(rect, f32::NAN, 10.0, 1.0, 20.0),
            (0.0, 0.0)
        );

        let (dx_up, dy_up) = compute_drag_auto_scroll_delta(rect, 200.0, 40.0, 1.0, 20.0);
        assert_eq!(dx_up, 0.0);
        assert!(dy_up < 0.0);

        let (_, dy_up_far) = compute_drag_auto_scroll_delta(rect, 200.0, -100.0, 1.0, 20.0);
        assert!(dy_up_far < dy_up);

        let (dx_down, dy_down) = compute_drag_auto_scroll_delta(rect, 200.0, 360.0, 1.0, 20.0);
        assert_eq!(dx_down, 0.0);
        assert!(dy_down > 0.0);
        assert!((dy_down + dy_up).abs() < 1e-4);

        let (dx_left, dy_left) = compute_drag_auto_scroll_delta(rect, 80.0, 150.0, 1.0, 20.0);
        assert!(dx_left < 0.0);
        assert_eq!(dy_left, 0.0);

        let (dx_right, dy_right) = compute_drag_auto_scroll_delta(rect, 520.0, 150.0, 1.0, 20.0);
        assert!(dx_right > 0.0);
        assert_eq!(dy_right, 0.0);
        assert!((dx_left + dx_right).abs() < 1e-4);
    }

    #[test]
    fn fold_map_and_inlay_hints_coordinate_mapping() {
        let text = (0..20)
            .map(|i| format!("let value_{i} = {i};"))
            .collect::<Vec<_>>()
            .join("\n");
        let doc = Document::from_text(&text);

        let view = EditorView::new(1280, 300, 1.0);
        let metrics = view.metrics(doc.len_lines());
        let pane = &metrics.panes[0];

        let mut fold_state = lumen_core::folding::FoldState::new();
        fold_state.set_ranges(vec![lumen_core::folding::FoldRange {
            start_line: 2,
            end_line: 11,
            kind: lumen_core::folding::FoldKind::Block,
        }]);
        assert!(fold_state.toggle_fold_at(2));
        let fold_map = fold_state.visual_line_map(doc.len_lines());
        assert_eq!(fold_map.visual_line_count(), 11);

        let full_max = view.max_scroll_logical_for_height_with_folds(200.0, doc.len_lines(), None);
        let folded_max =
            view.max_scroll_logical_for_height_with_folds(200.0, doc.len_lines(), Some(&fold_map));
        assert!(folded_max < full_max);

        let vis_range = view.visible_line_range_for_pane_with_folds(
            0.0,
            pane,
            doc.len_lines(),
            Some(&fold_map),
        );
        let visible_docs =
            visible_doc_lines_for_visual_range(vis_range, doc.len_lines(), Some(&fold_map));
        assert!(!visible_docs.contains(&5));
        assert!(visible_docs.contains(&2));
        assert!(visible_docs.contains(&12));

        let scrolled = view.ensure_cursor_visible_in_pane_with_folds(
            0.0,
            19,
            pane,
            doc.len_lines(),
            Some(&fold_map),
        );
        assert!(scrolled <= folded_max + 1e-4);

        let hints = vec![InlayHintItem {
            line: 0,
            col_utf16: 9,
            label: ": i32".to_string(),
            kind: InlayHintKind::Type,
            padding_left: false,
            padding_right: true,
        }];
        let caret_no_hint = view
            .caret_rect_px_in_pane_scrolled_ex(
                0.0,
                0.0,
                pane,
                0,
                12,
                12.0 * view.mono_cell_width_logical(),
                2.0,
                Some(&fold_map),
                &[],
            )
            .unwrap();
        let caret_with_hint = view
            .caret_rect_px_in_pane_scrolled_ex(
                0.0,
                0.0,
                pane,
                0,
                12,
                12.0 * view.mono_cell_width_logical(),
                2.0,
                Some(&fold_map),
                &hints,
            )
            .unwrap();
        let hint_chars = inlay_hint_display_text(&hints[0]).chars().count() as f32;
        assert!(
            ((caret_with_hint[0] - caret_no_hint[0]) - hint_chars * view.mono_cell_width_logical())
                .abs()
                < 1e-2
        );

        let hidden_caret = view.caret_rect_px_in_pane_scrolled_ex(
            0.0,
            0.0,
            pane,
            5,
            0,
            0.0,
            2.0,
            Some(&fold_map),
            &[],
        );
        assert!(hidden_caret.is_none());

        // Click on visual row 3 (which maps to doc line 12 when lines 3..=11 are folded)
        // and past the inlay hint on line 0.
        let line0_y = (pane.editor_top_y_px + TOP_PAD_LOGICAL + 5.0) as f64;
        let line0_x = caret_with_hint[0] as f64;
        let (hit_line0, hit_col0) = view.pixel_to_line_col_in_pane_ex(
            pane,
            0.0,
            0.0,
            &doc,
            line0_x,
            line0_y,
            Some(&fold_map),
            &hints,
        );
        assert_eq!(hit_line0, 0);
        assert_eq!(hit_col0, 12);

        let line3_vis_y =
            (pane.editor_top_y_px + TOP_PAD_LOGICAL + 3.0 * view.line_height_logical() + 5.0)
                as f64;
        let (hit_line3, _) = view.pixel_to_line_col_in_pane_ex(
            pane,
            0.0,
            0.0,
            &doc,
            (pane.text_origin_x_px + 10.0) as f64,
            line3_vis_y,
            Some(&fold_map),
            &[],
        );
        assert_eq!(hit_line3, 12);
    }
}
