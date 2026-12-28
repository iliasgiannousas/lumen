use lumen_core::search::InFileSearchOptions;
use lumen_core::{Document, MatchSpan, SearchState};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, LayoutMetrics};

const SEARCH_PANEL_MAX_W_LOGICAL: f32 = 340.0;
const SEARCH_PANEL_MIN_W_LOGICAL: f32 = 160.0;
const SEARCH_MARGIN_LOGICAL: f32 = 12.0;
const SEARCH_PAD_X_LOGICAL: f32 = 10.0;
const SEARCH_PAD_Y_LOGICAL: f32 = 6.0;
const SEARCH_ROW_GAP_LOGICAL: f32 = 6.0;
const SEARCH_COUNTER_W_LOGICAL: f32 = 58.0;
const SEARCH_TOGGLE_W_LOGICAL: f32 = 24.0;
const SEARCH_TOGGLE_GAP_LOGICAL: f32 = 4.0;
const SEARCH_REPLACE_BTN_W_LOGICAL: f32 = 60.0;
const SEARCH_REPLACE_ALL_BTN_W_LOGICAL: f32 = 42.0;
const SEARCH_ERROR_ROW_H_LOGICAL: f32 = 18.0;
const SEARCH_ROW_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 4.0;
const SEARCH_PANEL_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchOverlayField {
    #[default]
    Find,
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchOverlayAction {
    None,
    Redraw,
    JumpTo(MatchSpan),
    ReplaceCurrent,
    ReplaceAll,
    FocusEditor,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchOverlayHitTarget {
    FindInput,
    CaseSensitiveToggle,
    RegexToggle,
    WholeWordToggle,
    ReplaceInput,
    ReplaceButton,
    ReplaceAllButton,
    Panel,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchOverlayLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub input_rect_px: [f32; 4],
    pub input_origin_px: [f32; 2],
    pub input_bounds_px: [i32; 4],
    pub case_toggle_rect_px: [f32; 4],
    pub case_toggle_origin_px: [f32; 2],
    pub case_toggle_bounds_px: [i32; 4],
    pub regex_toggle_rect_px: [f32; 4],
    pub regex_toggle_origin_px: [f32; 2],
    pub regex_toggle_bounds_px: [i32; 4],
    pub word_toggle_rect_px: [f32; 4],
    pub word_toggle_origin_px: [f32; 2],
    pub word_toggle_bounds_px: [i32; 4],
    pub counter_origin_px: [f32; 2],
    pub counter_bounds_px: [i32; 4],
    pub error_badge_rect_px: Option<[f32; 4]>,
    pub error_badge_origin_px: Option<[f32; 2]>,
    pub error_badge_bounds_px: Option<[i32; 4]>,
    pub replace_mode: bool,
    pub replace_input_rect_px: Option<[f32; 4]>,
    pub replace_input_origin_px: Option<[f32; 2]>,
    pub replace_input_bounds_px: Option<[i32; 4]>,
    pub replace_btn_rect_px: Option<[f32; 4]>,
    pub replace_btn_origin_px: Option<[f32; 2]>,
    pub replace_btn_bounds_px: Option<[i32; 4]>,
    pub replace_all_btn_rect_px: Option<[f32; 4]>,
    pub replace_all_btn_origin_px: Option<[f32; 2]>,
    pub replace_all_btn_bounds_px: Option<[i32; 4]>,
    pub panel_bounds_px: [i32; 4],
    pub case_sensitive_active: bool,
    pub regex_active: bool,
    pub whole_word_active: bool,
    pub find_focused: bool,
    pub replace_focused: bool,
}

impl SearchOverlayLayout {
    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<SearchOverlayHitTarget> {
        if !rect_contains(self.panel_rect_px, x_px, y_px) {
            return None;
        }
        if rect_contains(self.case_toggle_rect_px, x_px, y_px) {
            return Some(SearchOverlayHitTarget::CaseSensitiveToggle);
        }
        if rect_contains(self.regex_toggle_rect_px, x_px, y_px) {
            return Some(SearchOverlayHitTarget::RegexToggle);
        }
        if rect_contains(self.word_toggle_rect_px, x_px, y_px) {
            return Some(SearchOverlayHitTarget::WholeWordToggle);
        }
        if rect_contains(self.input_rect_px, x_px, y_px) {
            return Some(SearchOverlayHitTarget::FindInput);
        }
        if let Some(r) = self.replace_btn_rect_px
            && rect_contains(r, x_px, y_px)
        {
            return Some(SearchOverlayHitTarget::ReplaceButton);
        }
        if let Some(r) = self.replace_all_btn_rect_px
            && rect_contains(r, x_px, y_px)
        {
            return Some(SearchOverlayHitTarget::ReplaceAllButton);
        }
        if let Some(r) = self.replace_input_rect_px
            && rect_contains(r, x_px, y_px)
        {
            return Some(SearchOverlayHitTarget::ReplaceInput);
        }
        Some(SearchOverlayHitTarget::Panel)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchOverlayState {
    open: bool,
    search: SearchState,
    cursor_char: usize,
    replace_mode: bool,
    replace_query: String,
    replace_cursor_char: usize,
    focused_field: SearchOverlayField,
}

impl SearchOverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_replace_mode(&self) -> bool {
        self.replace_mode
    }

    pub fn focused_field(&self) -> SearchOverlayField {
        self.focused_field
    }

    pub fn open(&mut self, doc: &Document) -> Option<MatchSpan> {
        self.open = true;
        self.replace_mode = false;
        self.focused_field = SearchOverlayField::Find;
        self.cursor_char = self.search.query().chars().count();
        self.search.update_matches(doc.rope());
        self.search.select_at_or_after(doc.cursor_char())
    }

    pub fn open_replace(&mut self, doc: &Document) -> Option<MatchSpan> {
        self.open = true;
        self.replace_mode = true;
        self.focused_field = SearchOverlayField::Find;
        self.cursor_char = self.search.query().chars().count();
        self.replace_cursor_char = self.replace_query.chars().count();
        self.search.update_matches(doc.rope());
        self.search.select_at_or_after(doc.cursor_char())
    }

    pub fn set_replace_mode(&mut self, enabled: bool) {
        self.replace_mode = enabled;
        if !enabled {
            self.focused_field = SearchOverlayField::Find;
        }
    }

    pub fn focus_find(&mut self) {
        self.focused_field = SearchOverlayField::Find;
    }

    pub fn focus_replace(&mut self) {
        if self.replace_mode {
            self.focused_field = SearchOverlayField::Replace;
        }
    }

    pub fn handle_tab(&mut self) -> SearchOverlayAction {
        if !self.replace_mode {
            return SearchOverlayAction::None;
        }
        self.focused_field = match self.focused_field {
            SearchOverlayField::Find => SearchOverlayField::Replace,
            SearchOverlayField::Replace => SearchOverlayField::Find,
        };
        SearchOverlayAction::Redraw
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn options(&self) -> InFileSearchOptions {
        self.search.options()
    }

    pub fn case_sensitive(&self) -> bool {
        self.search.options().case_sensitive
    }

    pub fn use_regex(&self) -> bool {
        self.search.options().use_regex
    }

    pub fn whole_word(&self) -> bool {
        self.search.options().whole_word
    }

    pub fn regex_error(&self) -> Option<&str> {
        self.search.regex_error()
    }

    pub fn toggle_case_sensitive(&mut self, doc: &Document) -> SearchOverlayAction {
        let cur = self.search.options().case_sensitive;
        self.search.set_case_sensitive(!cur, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn toggle_regex(&mut self, doc: &Document) -> SearchOverlayAction {
        let cur = self.search.options().use_regex;
        self.search.set_use_regex(!cur, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn toggle_whole_word(&mut self, doc: &Document) -> SearchOverlayAction {
        let cur = self.search.options().whole_word;
        self.search.set_whole_word(!cur, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn replace_query(&self) -> &str {
        &self.replace_query
    }

    pub fn set_replace_query(&mut self, text: &str) {
        self.replace_query = sanitize_single_line(text);
        self.replace_cursor_char = self.replace_query.chars().count();
    }

    pub fn replace_cursor_char(&self) -> usize {
        self.replace_cursor_char
            .min(self.replace_query.chars().count())
    }

    pub fn replace_cursor_byte_offset(&self) -> usize {
        char_to_byte_idx(&self.replace_query, self.replace_cursor_char())
    }

    pub fn replace_current(&mut self, doc: &mut Document) -> SearchOverlayAction {
        if self.search.regex_error().is_some() {
            return SearchOverlayAction::None;
        }
        let next = self.search.replace_match(doc, &self.replace_query);
        match next {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn replace_all(&mut self, doc: &mut Document) -> usize {
        if self.search.regex_error().is_some() {
            return 0;
        }
        self.search.replace_all(doc, &self.replace_query)
    }

    pub fn cursor_char(&self) -> usize {
        self.cursor_char.min(self.search.query().chars().count())
    }

    pub fn cursor_byte_offset(&self) -> usize {
        char_to_byte_idx(self.search.query(), self.cursor_char())
    }

    pub fn move_cursor_left(&mut self) -> bool {
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            let cur = self.replace_cursor_char();
            if cur == 0 {
                return false;
            }
            self.replace_cursor_char = cur - 1;
            return true;
        }
        let cur = self.cursor_char();
        if cur == 0 {
            return false;
        }
        self.cursor_char = cur - 1;
        true
    }

    pub fn move_cursor_right(&mut self) -> bool {
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            let len = self.replace_query.chars().count();
            let cur = self.replace_cursor_char.min(len);
            if cur >= len {
                return false;
            }
            self.replace_cursor_char = cur + 1;
            return true;
        }
        let len = self.search.query().chars().count();
        let cur = self.cursor_char.min(len);
        if cur >= len {
            return false;
        }
        self.cursor_char = cur + 1;
        true
    }

    pub fn move_cursor_home(&mut self) -> bool {
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            if self.replace_cursor_char == 0 {
                return false;
            }
            self.replace_cursor_char = 0;
            return true;
        }
        if self.cursor_char == 0 {
            return false;
        }
        self.cursor_char = 0;
        true
    }

    pub fn move_cursor_end(&mut self) -> bool {
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            let len = self.replace_query.chars().count();
            if self.replace_cursor_char == len {
                return false;
            }
            self.replace_cursor_char = len;
            return true;
        }
        let len = self.search.query().chars().count();
        if self.cursor_char == len {
            return false;
        }
        self.cursor_char = len;
        true
    }

    pub fn handle_escape(&mut self) -> SearchOverlayAction {
        self.close();
        SearchOverlayAction::Closed
    }

    pub fn handle_text(&mut self, text: &str, doc: &Document) -> SearchOverlayAction {
        let clean = sanitize_single_line(text);
        if clean.is_empty() {
            return SearchOverlayAction::None;
        }
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            let cur = self.replace_cursor_char();
            let insert_at = char_to_byte_idx(&self.replace_query, cur);
            self.replace_query.insert_str(insert_at, &clean);
            self.replace_cursor_char = cur + clean.chars().count();
            return SearchOverlayAction::Redraw;
        }
        let mut next_query = self.search.query().to_string();
        let insert_at = char_to_byte_idx(&next_query, self.cursor_char());
        next_query.insert_str(insert_at, &clean);
        self.cursor_char = self.cursor_char() + clean.chars().count();
        self.search.set_query(&next_query, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn handle_backspace(&mut self, doc: &Document) -> SearchOverlayAction {
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            let cur = self.replace_cursor_char();
            if cur == 0 {
                return SearchOverlayAction::None;
            }
            let start = char_to_byte_idx(&self.replace_query, cur - 1);
            let end = char_to_byte_idx(&self.replace_query, cur);
            self.replace_query.replace_range(start..end, "");
            self.replace_cursor_char = cur - 1;
            return SearchOverlayAction::Redraw;
        }
        let cur = self.cursor_char();
        if cur == 0 {
            return SearchOverlayAction::None;
        }
        let mut next_query = self.search.query().to_string();
        let start = char_to_byte_idx(&next_query, cur - 1);
        let end = char_to_byte_idx(&next_query, cur);
        next_query.replace_range(start..end, "");
        self.cursor_char = cur - 1;
        self.search.set_query(&next_query, doc.rope());
        match self.search.select_at_or_after(doc.cursor_char()) {
            Some(span) => SearchOverlayAction::JumpTo(span),
            None => SearchOverlayAction::Redraw,
        }
    }

    pub fn handle_delete(&mut self, doc: &Document) -> SearchOverlayAction {
        if self.replace_mode && self.focused_field == SearchOverlayField::Replace {
            let len = self.replace_query.chars().count();
            let cur = self.replace_cursor_char.min(len);
            if cur >= len {
                return SearchOverlayAction::None;
            }
            let start = char_to_byte_idx(&self.replace_query, cur);
            let end = char_to_byte_idx(&self.replace_query, cur + 1);
            self.replace_query.replace_range(start..end, "");
            self.replace_cursor_char = cur;
            return SearchOverlayAction::Redraw;
        }
        let len = self.search.query().chars().count();
        let cur = self.cursor_char.min(len);
        if cur >= len {
            return SearchOverlayAction::None;
        }
        let mut next_query = self.search.query().to_string();
        let start = char_to_byte_idx(&next_query, cur);
        let end = char_to_byte_idx(&next_query, cur + 1);
        next_query.replace_range(start..end, "");
        self.cursor_char = cur;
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
        let has_error = self.search.regex_error().is_some();
        let panel_h_logical = if self.replace_mode {
            SEARCH_PAD_Y_LOGICAL * 2.0 + SEARCH_ROW_H_LOGICAL * 2.0 + SEARCH_ROW_GAP_LOGICAL
        } else {
            SEARCH_PANEL_H_LOGICAL
        } + if has_error {
            SEARCH_ERROR_ROW_H_LOGICAL + SEARCH_ROW_GAP_LOGICAL
        } else {
            0.0
        };

        let margin_px = (SEARCH_MARGIN_LOGICAL * scale).round();
        let pad_x_px = (SEARCH_PAD_X_LOGICAL * scale).round();
        let pad_y_px = (SEARCH_PAD_Y_LOGICAL * scale).round();
        let row_gap_px = (SEARCH_ROW_GAP_LOGICAL * scale).round();
        let counter_w_px = (SEARCH_COUNTER_W_LOGICAL * scale).round();
        let toggle_w_px = (SEARCH_TOGGLE_W_LOGICAL * scale).round();
        let toggle_gap_px = (SEARCH_TOGGLE_GAP_LOGICAL * scale).round();
        let row_h_px = (SEARCH_ROW_H_LOGICAL * scale).round();
        let line_h_px = LINE_HEIGHT_LOGICAL * scale;

        let panel_w_px = (panel_w_logical * scale).round().max(1.0);
        let panel_h_px = (panel_h_logical * scale).round().max(1.0);
        let panel_x_px = (metrics.screen_w_px - panel_w_px - margin_px).max(0.0);
        let panel_y_px = metrics.editor_top_y_px + margin_px;
        let panel_right_px = panel_x_px + panel_w_px;
        let panel_bottom_px = panel_y_px + panel_h_px;

        let row1_y_px = panel_y_px + pad_y_px;
        let row1_h_px = if self.replace_mode || has_error {
            row_h_px
        } else {
            (panel_h_px - 2.0 * pad_y_px).max(line_h_px)
        };
        let row1_text_y_px = row1_y_px + ((row1_h_px - line_h_px) * 0.5).max(0.0);

        let counter_origin_x =
            (panel_right_px - pad_x_px - counter_w_px).max(panel_x_px + pad_x_px);
        let counter_origin_y = row1_text_y_px;
        let counter_right_px = (panel_right_px - pad_x_px).max(counter_origin_x);

        let word_x = (counter_origin_x - toggle_gap_px - toggle_w_px).max(panel_x_px + pad_x_px);
        let regex_x = (word_x - toggle_gap_px - toggle_w_px).max(panel_x_px + pad_x_px);
        let case_x = (regex_x - toggle_gap_px - toggle_w_px).max(panel_x_px + pad_x_px);

        let input_origin_x = panel_x_px + pad_x_px;
        let input_origin_y = row1_text_y_px;
        let input_right_px = (case_x - toggle_gap_px).max(input_origin_x);
        let input_rect_px = [
            input_origin_x,
            row1_y_px,
            (input_right_px - input_origin_x).max(0.0),
            row1_h_px,
        ];

        let toggle_rect = |x: f32| [x, row1_y_px, toggle_w_px, row1_h_px];
        let toggle_origin = |x: f32| [x + (3.0 * scale).round(), row1_text_y_px];
        let case_toggle_rect_px = toggle_rect(case_x);
        let regex_toggle_rect_px = toggle_rect(regex_x);
        let word_toggle_rect_px = toggle_rect(word_x);

        let mut next_y_px = row1_y_px + row1_h_px + row_gap_px;

        let (
            replace_input_rect_px,
            replace_input_origin_px,
            replace_input_bounds_px,
            replace_btn_rect_px,
            replace_btn_origin_px,
            replace_btn_bounds_px,
            replace_all_btn_rect_px,
            replace_all_btn_origin_px,
            replace_all_btn_bounds_px,
        ) = if self.replace_mode {
            let r_y = next_y_px;
            let r_text_y = r_y + ((row_h_px - line_h_px) * 0.5).max(0.0);
            let all_w = (SEARCH_REPLACE_ALL_BTN_W_LOGICAL * scale).round();
            let rep_w = (SEARCH_REPLACE_BTN_W_LOGICAL * scale).round();
            let all_x = (panel_right_px - pad_x_px - all_w).max(input_origin_x);
            let rep_x = (all_x - toggle_gap_px - rep_w).max(input_origin_x);
            let r_in_right = (rep_x - toggle_gap_px).max(input_origin_x);
            let r_in_rect = [
                input_origin_x,
                r_y,
                (r_in_right - input_origin_x).max(0.0),
                row_h_px,
            ];
            let rep_rect = [rep_x, r_y, rep_w, row_h_px];
            let all_rect = [all_x, r_y, all_w, row_h_px];
            next_y_px = r_y + row_h_px + row_gap_px;
            (
                Some(r_in_rect),
                Some([input_origin_x, r_text_y]),
                Some(make_bounds(input_origin_x, r_y, r_in_right, r_y + row_h_px)),
                Some(rep_rect),
                Some([rep_x + (4.0 * scale).round(), r_text_y]),
                Some(make_bounds(rep_x, r_y, rep_x + rep_w, r_y + row_h_px)),
                Some(all_rect),
                Some([all_x + (4.0 * scale).round(), r_text_y]),
                Some(make_bounds(all_x, r_y, all_x + all_w, r_y + row_h_px)),
            )
        } else {
            (None, None, None, None, None, None, None, None, None)
        };

        let (error_badge_rect_px, error_badge_origin_px, error_badge_bounds_px) = if has_error {
            let err_h = (SEARCH_ERROR_ROW_H_LOGICAL * scale).round();
            let err_w = (panel_right_px - pad_x_px - input_origin_x).max(0.0);
            let rect = [input_origin_x, next_y_px, err_w, err_h];
            (
                Some(rect),
                Some([input_origin_x, next_y_px]),
                Some(make_bounds(
                    input_origin_x,
                    next_y_px,
                    input_origin_x + err_w,
                    next_y_px + err_h,
                )),
            )
        } else {
            (None, None, None)
        };

        Some(SearchOverlayLayout {
            border_rect_px: [
                panel_x_px - 1.0,
                panel_y_px - 1.0,
                panel_w_px + 2.0,
                panel_h_px + 2.0,
            ],
            panel_rect_px: [panel_x_px, panel_y_px, panel_w_px, panel_h_px],
            input_rect_px,
            input_origin_px: [input_origin_x, input_origin_y],
            input_bounds_px: make_bounds(
                input_origin_x,
                row1_y_px,
                input_right_px,
                row1_y_px + row1_h_px,
            ),
            case_toggle_rect_px,
            case_toggle_origin_px: toggle_origin(case_x),
            case_toggle_bounds_px: make_bounds(
                case_x,
                row1_y_px,
                case_x + toggle_w_px,
                row1_y_px + row1_h_px,
            ),
            regex_toggle_rect_px,
            regex_toggle_origin_px: toggle_origin(regex_x),
            regex_toggle_bounds_px: make_bounds(
                regex_x,
                row1_y_px,
                regex_x + toggle_w_px,
                row1_y_px + row1_h_px,
            ),
            word_toggle_rect_px,
            word_toggle_origin_px: toggle_origin(word_x),
            word_toggle_bounds_px: make_bounds(
                word_x,
                row1_y_px,
                word_x + toggle_w_px,
                row1_y_px + row1_h_px,
            ),
            counter_origin_px: [counter_origin_x, counter_origin_y],
            counter_bounds_px: make_bounds(
                counter_origin_x,
                row1_y_px,
                counter_right_px,
                row1_y_px + row1_h_px,
            ),
            error_badge_rect_px,
            error_badge_origin_px,
            error_badge_bounds_px,
            replace_mode: self.replace_mode,
            replace_input_rect_px,
            replace_input_origin_px,
            replace_input_bounds_px,
            replace_btn_rect_px,
            replace_btn_origin_px,
            replace_btn_bounds_px,
            replace_all_btn_rect_px,
            replace_all_btn_origin_px,
            replace_all_btn_bounds_px,
            panel_bounds_px: make_bounds(panel_x_px, panel_y_px, panel_right_px, panel_bottom_px),
            case_sensitive_active: self.case_sensitive(),
            regex_active: self.use_regex(),
            whole_word_active: self.whole_word(),
            find_focused: self.focused_field == SearchOverlayField::Find,
            replace_focused: self.replace_mode && self.focused_field == SearchOverlayField::Replace,
        })
    }
}

fn sanitize_single_line(text: &str) -> String {
    text.chars()
        .filter(|&ch| {
            ch >= ' ' && ch != '\x7f' && !ch.is_control() && ch != '\u{2028}' && ch != '\u{2029}'
        })
        .collect()
}

fn make_bounds(left: f32, top: f32, right: f32, bottom: f32) -> [i32; 4] {
    let l = left.round() as i32;
    let t = top.round() as i32;
    let r = (right.round() as i32).max(l);
    let b = (bottom.round() as i32).max(t);
    [l, t, r, b]
}

fn rect_contains(rect: [f32; 4], x_px: f32, y_px: f32) -> bool {
    if !x_px.is_finite() || !y_px.is_finite() {
        return false;
    }
    let [rx, ry, rw, rh] = rect;
    rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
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

    #[test]
    fn cursor_movement_and_mid_string_editing() {
        let doc = Document::from_text("foobar fobar fbar");
        let mut overlay = SearchOverlayState::new();
        overlay.open(&doc);
        assert_eq!(overlay.cursor_char(), 0);
        assert!(!overlay.move_cursor_left());
        assert!(!overlay.move_cursor_right());

        overlay.handle_text("fobar", &doc);
        assert_eq!(overlay.query(), "fobar");
        assert_eq!(overlay.cursor_char(), 5);

        assert!(overlay.move_cursor_home());
        assert!(overlay.move_cursor_right());
        assert_eq!(overlay.cursor_char(), 1);
        overlay.handle_text("o", &doc);
        assert_eq!(overlay.query(), "foobar");
        assert_eq!(overlay.cursor_char(), 2);

        overlay.handle_delete(&doc);
        assert_eq!(overlay.query(), "fobar");
        assert_eq!(overlay.cursor_char(), 2);

        overlay.handle_backspace(&doc);
        assert_eq!(overlay.query(), "fbar");
        assert_eq!(overlay.cursor_char(), 1);

        assert!(overlay.move_cursor_end());
        assert_eq!(overlay.cursor_char(), 4);
        assert_eq!(overlay.handle_delete(&doc), SearchOverlayAction::None);

        overlay.close();
        overlay.open(&doc);
        assert_eq!(overlay.cursor_char(), 4);
    }
}
