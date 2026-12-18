use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{BufferId, BufferManager, Document, Selection};

pub const MIN_SPLIT_RATIO: f32 = 0.2;
pub const MAX_SPLIT_RATIO: f32 = 0.8;
pub const DEFAULT_SPLIT_RATIO: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PaneViewState {
    pub scroll_y: f32,
    pub cursor: usize,
    pub selection_anchor: Option<usize>,
    pub selections: Vec<Selection>,
    pub primary_index: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PaneState {
    pub id: usize,
    pub tabs: Vec<BufferId>,
    pub active_tab: usize,
    pub view_states: HashMap<BufferId, PaneViewState>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkspaceLayoutState {
    Single(PaneState),
    Split {
        axis: SplitAxis,
        ratio: f32,
        panes: [PaneState; 2],
        active_pane: usize,
    },
}

#[derive(Debug)]
pub struct ClosePaneTabOutcome {
    pub closed_buffer_id: BufferId,
    pub still_open_elsewhere: bool,
    pub replaced_with_untitled: bool,
    pub closed_doc: Option<Document>,
}

fn sanitize_scroll_y(scroll_y: f32) -> f32 {
    if scroll_y.is_finite() && scroll_y > 0.0 {
        scroll_y
    } else {
        0.0
    }
}

fn sanitize_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
    } else {
        DEFAULT_SPLIT_RATIO
    }
}

fn clamp_char_crlf(pos: usize, doc: &Document) -> usize {
    let len = doc.len_chars();
    let mut clamped = pos.min(len);
    let rope = doc.rope();
    if clamped > 0 && clamped < len && rope.char(clamped - 1) == '\r' && rope.char(clamped) == '\n'
    {
        clamped += 1;
    }
    clamped
}

impl PaneState {
    pub fn new(id: usize, initial_buffer: BufferId) -> Self {
        Self {
            id,
            tabs: vec![initial_buffer],
            active_tab: 0,
            view_states: HashMap::new(),
        }
    }

    pub fn active_buffer_id(&self) -> BufferId {
        self.tabs[self.active_tab]
    }

    pub fn open_or_focus_tab(&mut self, id: BufferId) {
        if let Some(pos) = self.tabs.iter().position(|&existing| existing == id) {
            self.active_tab = pos;
        } else {
            self.tabs.push(id);
            self.active_tab = self.tabs.len() - 1;
        }
    }

    pub fn switch_to(&mut self, index: usize) -> bool {
        if index < self.tabs.len() {
            self.active_tab = index;
            true
        } else {
            false
        }
    }

    pub fn next_tab(&mut self) -> usize {
        if !self.tabs.is_empty() {
            self.active_tab = (self.active_tab + 1) % self.tabs.len();
        }
        self.active_tab
    }

    pub fn prev_tab(&mut self) -> usize {
        if !self.tabs.is_empty() {
            if self.active_tab == 0 {
                self.active_tab = self.tabs.len() - 1;
            } else {
                self.active_tab -= 1;
            }
        }
        self.active_tab
    }

    pub fn close_tab(&mut self, index: usize) -> Option<BufferId> {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(index);
        self.view_states.remove(&removed);
        if index < self.active_tab {
            self.active_tab -= 1;
        } else {
            self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        }
        Some(removed)
    }

    pub fn save_view_state(&mut self, id: BufferId, doc: &Document, scroll_y: f32) {
        let len = doc.len_chars();
        let selections: Vec<Selection> = doc
            .selections()
            .iter()
            .map(|s| Selection::new(s.anchor.min(len), s.head.min(len)))
            .collect();
        self.view_states.insert(
            id,
            PaneViewState {
                scroll_y: sanitize_scroll_y(scroll_y),
                cursor: doc.cursor_char().min(len),
                selection_anchor: doc.selection_anchor().map(|a| a.min(len)),
                selections,
                primary_index: doc.primary_index(),
            },
        );
    }

    pub fn restore_view_state(&self, id: BufferId, doc: &mut Document) -> f32 {
        let view = self.view_states.get(&id).cloned().unwrap_or_default();
        let len = doc.len_chars();
        if !view.selections.is_empty() {
            doc.set_selections_clamped(&view.selections, view.primary_index);
        } else {
            let clamped_cursor = view.cursor.min(len);
            doc.clear_selection();
            if let Some(anchor) = view.selection_anchor {
                let clamped_anchor = anchor.min(len);
                doc.set_cursor_char(clamped_anchor, false);
                doc.set_cursor_char(clamped_cursor, true);
            } else {
                doc.set_cursor_char(clamped_cursor, false);
            }
        }
        sanitize_scroll_y(view.scroll_y)
    }

    fn clamp_view_for_buffer(&mut self, buffer_id: BufferId, doc: &Document) {
        if let Some(view) = self.view_states.get_mut(&buffer_id) {
            view.cursor = clamp_char_crlf(view.cursor, doc);
            view.selection_anchor = view
                .selection_anchor
                .map(|anchor| clamp_char_crlf(anchor, doc));
            if !view.selections.is_empty() {
                for sel in &mut view.selections {
                    sel.anchor = clamp_char_crlf(sel.anchor, doc);
                    sel.head = clamp_char_crlf(sel.head, doc);
                }
                view.primary_index = view.primary_index.min(view.selections.len() - 1);
                if let Some(primary) = view.selections.get(view.primary_index).copied() {
                    view.cursor = primary.head;
                    view.selection_anchor =
                        (!primary.is_empty()).then_some(primary.anchor);
                }
            }
            view.scroll_y = sanitize_scroll_y(view.scroll_y);
        }
    }
}

impl WorkspaceLayoutState {
    pub fn new(initial_buffer: BufferId) -> Self {
        Self::Single(PaneState::new(0, initial_buffer))
    }

    pub fn is_split(&self) -> bool {
        matches!(self, Self::Split { .. })
    }

    pub fn active_pane_index(&self) -> usize {
        match self {
            Self::Single(_) => 0,
            Self::Split { active_pane, .. } => (*active_pane).min(1),
        }
    }

    pub fn active_pane(&self) -> &PaneState {
        match self {
            Self::Single(pane) => pane,
            Self::Split {
                panes, active_pane, ..
            } => &panes[(*active_pane).min(1)],
        }
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneState {
        match self {
            Self::Single(pane) => pane,
            Self::Split {
                panes, active_pane, ..
            } => &mut panes[(*active_pane).min(1)],
        }
    }

    pub fn pane(&self, idx: usize) -> Option<&PaneState> {
        match self {
            Self::Single(pane) => (idx == 0).then_some(pane),
            Self::Split { panes, .. } => panes.get(idx),
        }
    }

    pub fn pane_mut(&mut self, idx: usize) -> Option<&mut PaneState> {
        match self {
            Self::Single(pane) => (idx == 0).then_some(pane),
            Self::Split { panes, .. } => panes.get_mut(idx),
        }
    }

    pub fn active_buffer_id(&self) -> BufferId {
        self.active_pane().active_buffer_id()
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        let sanitized = sanitize_ratio(ratio);
        if let Self::Split { ratio: r, .. } = self {
            *r = sanitized;
        }
    }

    pub fn split(&mut self, axis: SplitAxis) {
        match self {
            Self::Split { axis: cur_axis, .. } => {
                *cur_axis = axis;
            }
            Self::Single(_) => {
                let Self::Single(mut pane) =
                    std::mem::replace(self, Self::Single(PaneState::new(0, BufferId(0))))
                else {
                    unreachable!()
                };
                pane.id = 0;
                let active_buf = pane.active_buffer_id();
                let mut new_pane = PaneState::new(1, active_buf);
                if let Some(view) = pane.view_states.get(&active_buf).cloned() {
                    new_pane.view_states.insert(active_buf, view);
                }
                *self = Self::Split {
                    axis,
                    ratio: DEFAULT_SPLIT_RATIO,
                    panes: [pane, new_pane],
                    active_pane: 1,
                };
            }
        }
    }

    pub fn switch_orientation(&mut self) -> bool {
        match self {
            Self::Single(_) => false,
            Self::Split { axis, .. } => {
                *axis = match *axis {
                    SplitAxis::Vertical => SplitAxis::Horizontal,
                    SplitAxis::Horizontal => SplitAxis::Vertical,
                };
                true
            }
        }
    }

    pub fn close_active_pane(&mut self, buffers: &BufferManager) -> Vec<BufferId> {
        if !self.is_split() {
            return Vec::new();
        }
        let Self::Split {
            panes, active_pane, ..
        } = std::mem::replace(self, Self::Single(PaneState::new(0, BufferId(0))))
        else {
            unreachable!()
        };
        let [p0, p1] = panes;
        let (closing, mut surviving) = if active_pane == 0 {
            (p0, p1)
        } else {
            (p1, p0)
        };
        surviving.id = 0;

        let mut unreferenced_clean = Vec::new();
        for buf_id in closing.tabs {
            if surviving.tabs.contains(&buf_id) {
                continue;
            }
            if buffers.get(buf_id).is_some_and(Document::is_dirty) {
                surviving.tabs.push(buf_id);
                if let Some(view) = closing.view_states.get(&buf_id).cloned() {
                    surviving.view_states.insert(buf_id, view);
                }
            } else {
                unreferenced_clean.push(buf_id);
            }
        }

        *self = Self::Single(surviving);
        unreferenced_clean
    }

    pub fn close_tab_in_active_pane(&mut self, buffers: &mut BufferManager) -> ClosePaneTabOutcome {
        let (closed_buffer_id, replaced_with_untitled) = {
            let pane = self.active_pane_mut();
            let idx = pane.active_tab.min(pane.tabs.len() - 1);
            let closed_id = pane.tabs.remove(idx);
            pane.view_states.remove(&closed_id);
            if pane.tabs.is_empty() {
                let new_id = buffers.new_untitled();
                pane.tabs.push(new_id);
                pane.active_tab = 0;
                (closed_id, true)
            } else {
                pane.active_tab = pane.active_tab.min(pane.tabs.len() - 1);
                (closed_id, false)
            }
        };

        let still_open_elsewhere = self.is_buffer_open_anywhere(closed_buffer_id);
        let closed_doc = if still_open_elsewhere {
            None
        } else {
            buffers.close_buffer(closed_buffer_id)
        };

        ClosePaneTabOutcome {
            closed_buffer_id,
            still_open_elsewhere,
            replaced_with_untitled,
            closed_doc,
        }
    }

    pub fn focus_pane(&mut self, idx: usize) -> bool {
        match self {
            Self::Single(_) => idx == 0,
            Self::Split { active_pane, .. } => {
                if idx < 2 {
                    *active_pane = idx;
                    true
                } else {
                    false
                }
            }
        }
    }

    pub fn focus_other_pane(&mut self) -> bool {
        match self {
            Self::Single(_) => false,
            Self::Split { active_pane, .. } => {
                *active_pane = 1 - (*active_pane).min(1);
                true
            }
        }
    }

    pub fn is_buffer_open_anywhere(&self, id: BufferId) -> bool {
        match self {
            Self::Single(pane) => pane.tabs.contains(&id),
            Self::Split { panes, .. } => panes[0].tabs.contains(&id) || panes[1].tabs.contains(&id),
        }
    }

    pub fn clamp_pane_views(&mut self, buffer_id: BufferId, doc: &Document) {
        match self {
            Self::Single(pane) => {
                pane.clamp_view_for_buffer(buffer_id, doc);
            }
            Self::Split { panes, .. } => {
                panes[0].clamp_view_for_buffer(buffer_id, doc);
                panes[1].clamp_view_for_buffer(buffer_id, doc);
            }
        }
    }
}
