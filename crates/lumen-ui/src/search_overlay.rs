use lumen_core::{Document, MatchSpan, SearchState};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics};

const SEARCH_PANEL_MAX_W_LOGICAL: f32 = 320.0;
const SEARCH_PANEL_MIN_W_LOGICAL: f32 = 160.0;
const SEARCH_MARGIN_LOGICAL: f32 = 12.0;
const SEARCH_PAD_X_LOGICAL: f32 = 10.0;
const SEARCH_PAD_Y_LOGICAL: f32 = 6.0;
const SEARCH_COUNTER_W_LOGICAL: f32 = 64.0;
const SEARCH_PANEL_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchOverlayAction {
    None,
    Redraw,
    JumpTo(MatchSpan),
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchOverlayLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub input_origin_px: [f32; 2],
    pub input_bounds_px: [i32; 4],
    pub counter_origin_px: [f32; 2],
    pub counter_bounds_px: [i32; 4],
    pub panel_bounds_px: [i32; 4],
}

#[derive(Debug, Clone, Default)]
pub struct SearchOverlayState {
    open: bool,
    search: SearchState,
}

impl SearchOverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, doc: &Document) -> Option<MatchSpan> {
        self.open = true;
        self.search.update_matches(doc.rope());
        self.search.select_at_or_after(doc.cursor_char())
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn handle_escape(&mut self) -> SearchOverlayAction {
        self.close();
        SearchOverlayAction::Closed
    }

    pub fn handle_text(&mut self, text: &str, doc: &Document) -> SearchOverlayAction {
        let mut next_query = self.search.query().to_string();
        let mut pushed = false;
        for ch in text.chars() {
            if ch >= ' ' && ch != '\x7f' && !ch.is_control() && ch != '\u{2028}' && ch != '\u{2029}'
            {
                next_query.push(ch);
                pushed = true;
            }
        }
        if !pushed {
            return SearchOverlayAction::None;
        }
        self.search.set_query(&next_query, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn handle_backspace(&mut self, doc: &Document) -> SearchOverlayAction {
        let mut next_query = self.search.query().to_string();
        if next_query.pop().is_none() {
            return SearchOverlayAction::None;
        }
        self.search.set_query(&next_query, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn query(&self) -> &str {
        self.search.query()
    }

    pub fn matches(&self) -> &[MatchSpan] {
        self.search.matches()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.search.active_index()
    }

    pub fn active_match(&self) -> Option<MatchSpan> {
        self.search.active_match()
    }

    pub fn counter_label(&self) -> String {
        self.search.counter_label()
    }

    pub fn next_match(&mut self) -> Option<MatchSpan> {
        self.search.next_match()
    }

    pub fn prev_match(&mut self) -> Option<MatchSpan> {
        self.search.prev_match()
    }

    pub fn refresh(&mut self, doc: &Document) {
        self.search.update_matches(doc.rope());
    }

    pub fn layout(&self, metrics: &LayoutMetrics) -> Option<SearchOverlayLayout> {
        if !self.open
            || !metrics.screen_w_px.is_finite()
            || !metrics.screen_h_px.is_finite()
            || metrics.screen_w_px <= 0.0
            || metrics.screen_h_px <= 0.0
        {
            return None;
        }

        let scale = sanitize_scale(metrics.scale_factor);
        let screen_w_logical = metrics.screen_w_px / scale;
        let panel_w_logical = SEARCH_PANEL_MAX_W_LOGICAL
            .min((screen_w_logical - 2.0 * SEARCH_MARGIN_LOGICAL).max(SEARCH_PANEL_MIN_W_LOGICAL))
            .min(screen_w_logical);
        let panel_h_logical = SEARCH_PANEL_H_LOGICAL;

        let margin_px = (SEARCH_MARGIN_LOGICAL * scale).round();
        let pad_x_px = (SEARCH_PAD_X_LOGICAL * scale).round();
        let pad_y_px = (SEARCH_PAD_Y_LOGICAL * scale).round();
        let counter_w_px = (SEARCH_COUNTER_W_LOGICAL * scale).round();

        let panel_w_px = (panel_w_logical * scale).round().max(1.0);
        let panel_h_px = (panel_h_logical * scale).round().max(1.0);
        let panel_x_px = (metrics.screen_w_px - panel_w_px - margin_px).max(0.0);
        let panel_y_px = metrics.editor_top_y_px + margin_px;

        let input_origin_x = panel_x_px + pad_x_px;
        let input_origin_y = panel_y_px + pad_y_px;
        let counter_origin_x = (panel_x_px + panel_w_px - counter_w_px).max(input_origin_x);
        let counter_origin_y = panel_y_px + pad_y_px;

        let input_right_px =
            (panel_x_px + panel_w_px - counter_w_px - pad_x_px).max(input_origin_x);
        let counter_right_px = (panel_x_px + panel_w_px - pad_x_px).max(counter_origin_x);
        let panel_bottom_px = panel_y_px + panel_h_px;

        Some(SearchOverlayLayout {
            border_rect_px: [
                panel_x_px - 1.0,
                panel_y_px - 1.0,
                panel_w_px + 2.0,
                panel_h_px + 2.0,
            ],
            panel_rect_px: [panel_x_px, panel_y_px, panel_w_px, panel_h_px],
            input_origin_px: [input_origin_x, input_origin_y],
            input_bounds_px: [
                input_origin_x.round() as i32,
                panel_y_px.round() as i32,
                input_right_px.round() as i32,
                panel_bottom_px.round() as i32,
            ],
            counter_origin_px: [counter_origin_x, counter_origin_y],
            counter_bounds_px: [
                counter_origin_x.round() as i32,
                panel_y_px.round() as i32,
                counter_right_px.round() as i32,
                panel_bottom_px.round() as i32,
            ],
            panel_bounds_px: [
                panel_x_px.round() as i32,
                panel_y_px.round() as i32,
                (panel_x_px + panel_w_px).round() as i32,
                panel_bottom_px.round() as i32,
            ],
        })
    }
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
    use crate::editor_view::EditorView;

    #[test]
    fn open_type_cycle_backspace_and_close_preserve_query() {
        let mut doc = Document::from_text("alpha beta ALPHA gamma alpha");
        let mut overlay = SearchOverlayState::new();
        assert!(!overlay.is_open());

        overlay.open(&doc);
        assert!(overlay.is_open());
        assert_eq!(overlay.counter_label(), "0/0");

        // Control chars and newlines are ignored.
        assert_eq!(
            overlay.handle_text("\n\r\t\x7f", &doc),
            SearchOverlayAction::None
        );

        let action = overlay.handle_text("alpha", &doc);
        assert!(matches!(action, SearchOverlayAction::JumpTo(_)));
        assert_eq!(overlay.matches().len(), 3);
        assert_eq!(overlay.counter_label(), "1/3");

        assert_eq!(overlay.next_match().unwrap().char_start, 11);
        assert_eq!(overlay.counter_label(), "2/3");
        assert_eq!(overlay.prev_match().unwrap().char_start, 0);
        assert_eq!(overlay.counter_label(), "1/3");

        assert!(matches!(
            overlay.handle_backspace(&doc),
            SearchOverlayAction::JumpTo(_)
        ));
        assert_eq!(overlay.query(), "alph");

        overlay.close();
        assert!(!overlay.is_open());
        assert_eq!(overlay.query(), "alph");

        doc.set_cursor_line_col(0, 10);
        overlay.open(&doc);
        assert!(overlay.is_open());
        assert_eq!(overlay.active_match().unwrap().char_start, 11);
    }

    #[test]
    fn layout_positions_top_right_below_tab_bar_at_1280x720_and_320x200() {
        let doc = Document::from_text("hello");
        let mut overlay = SearchOverlayState::new();
        let view_large = EditorView::new(1280, 720, 1.0);
        assert!(overlay.layout(&view_large.metrics(1)).is_none());

        overlay.open(&doc);
        let m_large = view_large.metrics(1);
        let l_large = overlay.layout(&m_large).unwrap();
        assert_eq!(l_large.panel_rect_px[1], m_large.editor_top_y_px + 12.0);
        assert_eq!(
            l_large.panel_rect_px[0] + l_large.panel_rect_px[2],
            1280.0 - 12.0
        );
        assert!(l_large.input_bounds_px[2] <= l_large.counter_bounds_px[0]);

        let view_small = EditorView::new(320, 200, 1.0);
        let m_small = view_small.metrics(1);
        let l_small = overlay.layout(&m_small).unwrap();
        assert!(l_small.panel_rect_px[0] >= 0.0);
        assert!(l_small.panel_rect_px[0] + l_small.panel_rect_px[2] <= 320.0);
        assert!(l_small.panel_rect_px[1] >= m_small.editor_top_y_px);
        assert!(l_small.input_bounds_px[2] <= l_small.counter_bounds_px[0]);
    }
}
