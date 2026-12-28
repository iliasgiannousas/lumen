use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{BufferId, BufferManager, Document, Selection, TabInfo, TabMeta};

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

pub const DEFAULT_CLOSED_TAB_HISTORY_CAP: usize = 50;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PaneTabState {
    pub pinned: Vec<BufferId>,
    pub preview_tab: Option<BufferId>,
}

impl PaneTabState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_pinned(&self, id: BufferId) -> bool {
        self.pinned.contains(&id)
    }

    pub fn is_preview(&self, id: BufferId) -> bool {
        self.preview_tab == Some(id) && !self.is_pinned(id)
    }

    pub fn promote_preview(&mut self) -> Option<BufferId> {
        self.preview_tab.take()
    }

    pub fn promote_if_preview(&mut self, id: BufferId) -> bool {
        if self.preview_tab == Some(id) {
            self.preview_tab = None;
            true
        } else {
            false
        }
    }

    pub fn pinned_count_in(&self, tabs: &[BufferId]) -> usize {
        tabs.iter().take_while(|id| self.is_pinned(**id)).count()
    }

    pub fn retain_existing(&mut self, tabs: &[BufferId]) {
        self.pinned.retain(|id| tabs.contains(id));
        if let Some(prev) = self.preview_tab
            && (!tabs.contains(&prev) || self.is_pinned(prev))
        {
            self.preview_tab = None;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTabEntry {
    pub path: Option<PathBuf>,
    pub title: String,
    pub pane_id: usize,
    pub tab_index: usize,
    pub was_pinned: bool,
    pub scroll_y: f32,
    pub cursor: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTabHistory {
    entries: Vec<ClosedTabEntry>,
    max_entries: usize,
}

impl Default for ClosedTabHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl ClosedTabHistory {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CLOSED_TAB_HISTORY_CAP)
    }

    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_entries: max_entries.max(1),
        }
    }

    pub fn push(&mut self, entry: ClosedTabEntry) {
        if self.entries.len() >= self.max_entries {
            let overflow = self.entries.len() + 1 - self.max_entries;
            self.entries.drain(0..overflow);
        }
        self.entries.push(entry);
    }

    pub fn pop(&mut self) -> Option<ClosedTabEntry> {
        self.entries.pop()
    }

    pub fn peek(&self) -> Option<&ClosedTabEntry> {
        self.entries.last()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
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

    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return false;
        }
        let active_id = self.tabs.get(self.active_tab).copied();
        let moved = self.tabs.remove(from);
        self.tabs.insert(to, moved);
        if let Some(id) = active_id
            && let Some(new_active) = self.tabs.iter().position(|&t| t == id)
        {
            self.active_tab = new_active;
        }
        true
    }

    pub fn close_other_tabs(&mut self, keep_index: usize) -> Vec<BufferId> {
        if keep_index >= self.tabs.len() || self.tabs.len() <= 1 {
            return Vec::new();
        }
        let keep_id = self.tabs[keep_index];
        let mut closed = Vec::with_capacity(self.tabs.len() - 1);
        for (idx, &id) in self.tabs.iter().enumerate() {
            if idx != keep_index {
                closed.push(id);
                self.view_states.remove(&id);
            }
        }
        self.tabs = vec![keep_id];
        self.active_tab = 0;
        closed
    }

    pub fn close_tabs_to_right(&mut self, index: usize) -> Vec<BufferId> {
        if index + 1 >= self.tabs.len() {
            return Vec::new();
        }
        let active_id = self.tabs.get(self.active_tab).copied();
        let closed: Vec<BufferId> = self.tabs.drain((index + 1)..).collect();
        for &id in &closed {
            self.view_states.remove(&id);
        }
        if let Some(id) = active_id
            && let Some(pos) = self.tabs.iter().position(|&t| t == id)
        {
            self.active_tab = pos;
        } else {
            self.active_tab = self.tabs.len().saturating_sub(1);
        }
        closed
    }

    /// Re-groups pinned tabs at the left of `self.tabs` while preserving relative order
    /// within the pinned prefix and unpinned suffix, and keeps `active_tab` on the same buffer.
    pub fn normalize_pinned_order(&mut self, tab_state: &mut PaneTabState) {
        tab_state.retain_existing(&self.tabs);
        let active_id = self.tabs.get(self.active_tab).copied();
        let mut pinned_group = Vec::new();
        let mut unpinned_group = Vec::new();
        for &id in &self.tabs {
            if tab_state.is_pinned(id) {
                pinned_group.push(id);
            } else {
                unpinned_group.push(id);
            }
        }
        pinned_group.extend(unpinned_group);
        self.tabs = pinned_group;
        if let Some(id) = active_id
            && let Some(pos) = self.tabs.iter().position(|&t| t == id)
        {
            self.active_tab = pos;
        } else {
            self.active_tab = self.active_tab.min(self.tabs.len().saturating_sub(1));
        }
    }

    pub fn pin_tab(&mut self, index: usize, tab_state: &mut PaneTabState) -> bool {
        let Some(&id) = self.tabs.get(index) else {
            return false;
        };
        if tab_state.is_pinned(id) {
            self.normalize_pinned_order(tab_state);
            return true;
        }
        tab_state.promote_if_preview(id);
        tab_state.pinned.push(id);
        self.normalize_pinned_order(tab_state);
        true
    }

    pub fn unpin_tab(&mut self, index: usize, tab_state: &mut PaneTabState) -> bool {
        let Some(&id) = self.tabs.get(index) else {
            return false;
        };
        if !tab_state.is_pinned(id) {
            return false;
        }
        tab_state.pinned.retain(|&p| p != id);
        self.normalize_pinned_order(tab_state);
        true
    }

    pub fn toggle_pin_tab(&mut self, index: usize, tab_state: &mut PaneTabState) -> Option<bool> {
        let &id = self.tabs.get(index)?;
        if tab_state.is_pinned(id) {
            self.unpin_tab(index, tab_state);
            Some(false)
        } else {
            self.pin_tab(index, tab_state);
            Some(true)
        }
    }

    /// Reorders tabs while keeping pinned tabs grouped on the left:
    /// pinned tabs may only move within the pinned prefix, and unpinned tabs
    /// may only move within the unpinned suffix.
    pub fn move_tab_with_state(
        &mut self,
        from: usize,
        to: usize,
        tab_state: &mut PaneTabState,
    ) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return false;
        }
        self.normalize_pinned_order(tab_state);
        let pinned_count = tab_state.pinned_count_in(&self.tabs);
        let from_pinned = from < pinned_count;
        let clamped_to = if from_pinned {
            if pinned_count == 0 {
                return false;
            }
            to.min(pinned_count - 1)
        } else {
            to.max(pinned_count).min(self.tabs.len() - 1)
        };
        self.move_tab(from, clamped_to)
    }

    /// Opens `id` as a preview tab (italic), replacing any existing preview tab in-place,
    /// or focuses `id` if it is already open in this pane.
    pub fn open_preview_tab(
        &mut self,
        id: BufferId,
        tab_state: &mut PaneTabState,
    ) -> Option<BufferId> {
        if let Some(pos) = self.tabs.iter().position(|&existing| existing == id) {
            self.active_tab = pos;
            return None;
        }
        if let Some(prev_id) = tab_state.preview_tab
            && !tab_state.is_pinned(prev_id)
            && let Some(prev_pos) = self.tabs.iter().position(|&existing| existing == prev_id)
        {
            self.tabs[prev_pos] = id;
            self.view_states.remove(&prev_id);
            self.active_tab = prev_pos;
            tab_state.preview_tab = Some(id);
            return Some(prev_id);
        }
        self.tabs.push(id);
        self.active_tab = self.tabs.len() - 1;
        tab_state.preview_tab = Some(id);
        None
    }

    /// Opens or focuses `id` as a permanent (non-preview) tab.
    pub fn open_permanent_tab(&mut self, id: BufferId, tab_state: &mut PaneTabState) {
        self.open_or_focus_tab(id);
        tab_state.promote_if_preview(id);
    }

    pub fn promote_preview_tab(&mut self, id: BufferId, tab_state: &mut PaneTabState) -> bool {
        tab_state.promote_if_preview(id)
    }

    pub fn close_tab_with_state(
        &mut self,
        index: usize,
        tab_state: &mut PaneTabState,
    ) -> Option<BufferId> {
        let removed = self.close_tab(index)?;
        tab_state.retain_existing(&self.tabs);
        Some(removed)
    }

    pub fn close_other_tabs_respecting_pins(
        &mut self,
        keep_index: usize,
        tab_state: &mut PaneTabState,
    ) -> Vec<BufferId> {
        if keep_index >= self.tabs.len() || self.tabs.len() <= 1 {
            return Vec::new();
        }
        let keep_id = self.tabs[keep_index];
        self.normalize_pinned_order(tab_state);
        let active_id = self.tabs.get(self.active_tab).copied();
        let mut kept = Vec::with_capacity(self.tabs.len());
        let mut closed = Vec::new();
        for &id in &self.tabs {
            if id == keep_id || tab_state.is_pinned(id) {
                kept.push(id);
            } else {
                closed.push(id);
                self.view_states.remove(&id);
            }
        }
        self.tabs = kept;
        if let Some(aid) = active_id
            && let Some(pos) = self.tabs.iter().position(|&t| t == aid)
        {
            self.active_tab = pos;
        } else if let Some(pos) = self.tabs.iter().position(|&t| t == keep_id) {
            self.active_tab = pos;
        } else {
            self.active_tab = 0;
        }
        tab_state.retain_existing(&self.tabs);
        closed
    }

    pub fn close_tabs_to_right_respecting_pins(
        &mut self,
        index: usize,
        tab_state: &mut PaneTabState,
    ) -> Vec<BufferId> {
        if index + 1 >= self.tabs.len() {
            return Vec::new();
        }
        let anchor_id = self.tabs[index];
        self.normalize_pinned_order(tab_state);
        let anchor_pos = self
            .tabs
            .iter()
            .position(|&t| t == anchor_id)
            .unwrap_or(index);
        let active_id = self.tabs.get(self.active_tab).copied();
        let mut kept = Vec::with_capacity(self.tabs.len());
        let mut closed = Vec::new();
        for (idx, &id) in self.tabs.iter().enumerate() {
            if idx <= anchor_pos || tab_state.is_pinned(id) {
                kept.push(id);
            } else {
                closed.push(id);
                self.view_states.remove(&id);
            }
        }
        self.tabs = kept;
        if let Some(aid) = active_id
            && let Some(pos) = self.tabs.iter().position(|&t| t == aid)
        {
            self.active_tab = pos;
        } else {
            self.active_tab = self.tabs.len().saturating_sub(1);
        }
        tab_state.retain_existing(&self.tabs);
        closed
    }

    pub fn tab_metas_for(&self, buffers: &BufferManager, tab_state: &PaneTabState) -> Vec<TabMeta> {
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(index, &id)| {
                let doc = buffers.get(id)?;
                Some(TabMeta {
                    info: TabInfo {
                        index,
                        tab_id: id.raw(),
                        file_name: doc.file_name().to_string(),
                        is_dirty: doc.is_dirty(),
                        is_active: index == self.active_tab,
                    },
                    path: doc.path().map(PathBuf::from),
                    is_pinned: tab_state.is_pinned(id),
                    is_preview: tab_state.is_preview(id),
                })
            })
            .collect()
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
                    view.selection_anchor = (!primary.is_empty()).then_some(primary.anchor);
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
        let (closing, mut surviving) = if active_pane == 0 { (p0, p1) } else { (p1, p0) };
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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkspaceLeafLayout {
    pub pane_id: u64,
    pub rect_px: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceDividerLayout {
    pub path: Vec<bool>,
    pub axis: SplitAxis,
    pub line_rect_px: [f32; 4],
    pub hit_rect_px: [f32; 4],
    pub container_rect_px: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkspaceSplitNode {
    Leaf(u64),
    Split {
        axis: SplitAxis,
        ratio: f32,
        first: Box<WorkspaceSplitNode>,
        second: Box<WorkspaceSplitNode>,
    },
}

impl WorkspaceSplitNode {
    pub fn is_split(&self) -> bool {
        matches!(self, Self::Split { .. })
    }

    pub fn split_leaf(&mut self, target_id: u64, axis: SplitAxis, new_id: u64) -> bool {
        match self {
            Self::Leaf(id) if *id == target_id => {
                let existing = *id;
                *self = Self::Split {
                    axis,
                    ratio: DEFAULT_SPLIT_RATIO,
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

    pub fn contains_leaf(&self, target_id: u64) -> bool {
        match self {
            Self::Leaf(id) => *id == target_id,
            Self::Split { first, second, .. } => {
                first.contains_leaf(target_id) || second.contains_leaf(target_id)
            }
        }
    }

    pub fn switch_orientation_near(&mut self, target_id: u64) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split {
                axis,
                first,
                second,
                ..
            } => {
                let direct_child = matches!(first.as_ref(), Self::Leaf(id) if *id == target_id)
                    || matches!(second.as_ref(), Self::Leaf(id) if *id == target_id);
                if direct_child {
                    *axis = match *axis {
                        SplitAxis::Vertical => SplitAxis::Horizontal,
                        SplitAxis::Horizontal => SplitAxis::Vertical,
                    };
                    true
                } else {
                    first.switch_orientation_near(target_id)
                        || second.switch_orientation_near(target_id)
                }
            }
        }
    }

    pub fn set_ratio_at_path(&mut self, path: &[bool], ratio: f32) -> bool {
        let sanitized = sanitize_ratio(ratio);
        let mut cur = self;
        for &go_second in path {
            match cur {
                Self::Split { first, second, .. } => {
                    cur = if go_second { second } else { first };
                }
                Self::Leaf(_) => return false,
            }
        }
        if let Self::Split { ratio: r, .. } = cur {
            *r = sanitized;
            true
        } else {
            false
        }
    }

    pub fn layout(
        &self,
        rect_px: [f32; 4],
        scale_factor: f32,
        out_leaves: &mut Vec<WorkspaceLeafLayout>,
        out_dividers: &mut Vec<WorkspaceDividerLayout>,
    ) {
        let mut path = Vec::new();
        self.layout_with_path(rect_px, scale_factor, &mut path, out_leaves, out_dividers);
    }

    fn layout_with_path(
        &self,
        rect_px: [f32; 4],
        scale_factor: f32,
        path: &mut Vec<bool>,
        out_leaves: &mut Vec<WorkspaceLeafLayout>,
        out_dividers: &mut Vec<WorkspaceDividerLayout>,
    ) {
        let [x, y, w, h] = rect_px;
        let w = w.max(0.0);
        let h = h.max(0.0);
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        match self {
            Self::Leaf(pane_id) => {
                out_leaves.push(WorkspaceLeafLayout {
                    pane_id: *pane_id,
                    rect_px: [x, y, w, h],
                });
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let r = sanitize_ratio(*ratio);
                match axis {
                    SplitAxis::Vertical => {
                        let divider_w = if w >= 3.0 { 1.0 } else { 0.0 };
                        let usable_w = (w - divider_w).max(0.0);
                        let first_w = (usable_w * r).round().min(usable_w);
                        let divider_x = x + first_w;
                        let second_x = divider_x + divider_w;
                        let second_w = (x + w - second_x).max(0.0);

                        path.push(false);
                        first.layout_with_path(
                            [x, y, first_w, h],
                            scale,
                            path,
                            out_leaves,
                            out_dividers,
                        );
                        path.pop();

                        if divider_w > 0.0 {
                            let hit_x = (divider_x - 2.0 * scale).max(x);
                            let hit_right = (divider_x + 2.0 * scale).min(x + w);
                            out_dividers.push(WorkspaceDividerLayout {
                                path: path.clone(),
                                axis: *axis,
                                line_rect_px: [divider_x, y, divider_w, h],
                                hit_rect_px: [hit_x, y, (hit_right - hit_x).max(0.0), h],
                                container_rect_px: [x, y, w, h],
                            });
                        }

                        path.push(true);
                        second.layout_with_path(
                            [second_x, y, second_w, h],
                            scale,
                            path,
                            out_leaves,
                            out_dividers,
                        );
                        path.pop();
                    }
                    SplitAxis::Horizontal => {
                        let divider_h = if h >= 3.0 { 1.0 } else { 0.0 };
                        let usable_h = (h - divider_h).max(0.0);
                        let first_h = (usable_h * r).round().min(usable_h);
                        let divider_y = y + first_h;
                        let second_y = divider_y + divider_h;
                        let second_h = (y + h - second_y).max(0.0);

                        path.push(false);
                        first.layout_with_path(
                            [x, y, w, first_h],
                            scale,
                            path,
                            out_leaves,
                            out_dividers,
                        );
                        path.pop();

                        if divider_h > 0.0 {
                            let hit_y = (divider_y - 2.0 * scale).max(y);
                            let hit_bottom = (divider_y + 2.0 * scale).min(y + h);
                            out_dividers.push(WorkspaceDividerLayout {
                                path: path.clone(),
                                axis: *axis,
                                line_rect_px: [x, divider_y, w, divider_h],
                                hit_rect_px: [x, hit_y, w, (hit_bottom - hit_y).max(0.0)],
                                container_rect_px: [x, y, w, h],
                            });
                        }

                        path.push(true);
                        second.layout_with_path(
                            [x, second_y, w, second_h],
                            scale,
                            path,
                            out_leaves,
                            out_dividers,
                        );
                        path.pop();
                    }
                }
            }
        }
    }
}
