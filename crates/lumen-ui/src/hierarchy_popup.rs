use lumen_lsp::{HierarchyItemInfo, LocationTarget};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

const HIERARCHY_MAX_W_LOGICAL: f32 = 560.0;
const HIERARCHY_MAX_H_LOGICAL: f32 = 380.0;
const HIERARCHY_HEADER_H_LOGICAL: f32 = 28.0;
const HIERARCHY_ROW_H_LOGICAL: f32 = LINE_HEIGHT_LOGICAL + 2.0;
const HIERARCHY_PAD_X_LOGICAL: f32 = 10.0;
const HIERARCHY_PAD_Y_LOGICAL: f32 = 6.0;
const HIERARCHY_INDENT_LOGICAL: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HierarchyKind {
    #[default]
    Call,
    Type,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HierarchyDirection {
    #[default]
    IncomingOrSupertypes,
    OutgoingOrSubtypes,
}

impl HierarchyDirection {
    pub fn label(self, kind: HierarchyKind) -> &'static str {
        match (kind, self) {
            (HierarchyKind::Call, Self::IncomingOrSupertypes) => "Incoming",
            (HierarchyKind::Call, Self::OutgoingOrSubtypes) => "Outgoing",
            (HierarchyKind::Type, Self::IncomingOrSupertypes) => "Supertypes",
            (HierarchyKind::Type, Self::OutgoingOrSubtypes) => "Subtypes",
        }
    }

    pub fn flipped(self) -> Self {
        match self {
            Self::IncomingOrSupertypes => Self::OutgoingOrSubtypes,
            Self::OutgoingOrSubtypes => Self::IncomingOrSupertypes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyNode {
    pub item: HierarchyItemInfo,
    pub expanded: bool,
    pub children_loaded: bool,
    pub children: Vec<HierarchyNode>,
}

impl HierarchyNode {
    pub fn from_info(item: HierarchyItemInfo) -> Self {
        let children: Vec<HierarchyNode> = item
            .children
            .iter()
            .cloned()
            .map(HierarchyNode::from_info)
            .collect();
        let children_loaded = !children.is_empty();
        let expanded = !children.is_empty();
        Self {
            item,
            expanded,
            children_loaded,
            children,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatHierarchyRow {
    pub node_path: Vec<usize>,
    pub depth: usize,
    pub item: HierarchyItemInfo,
    pub expanded: bool,
    pub children_loaded: bool,
    pub has_children: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HierarchyAction {
    None,
    Redraw,
    RequestChildren {
        item: HierarchyItemInfo,
        direction: HierarchyDirection,
    },
    SwitchDirection {
        root_item: Option<HierarchyItemInfo>,
        direction: HierarchyDirection,
    },
    JumpTo(LocationTarget),
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HierarchyHitTarget {
    DirectionTab(HierarchyDirection),
    Row(usize),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HierarchyPopupState {
    pub visible: bool,
    pub kind: HierarchyKind,
    pub direction: HierarchyDirection,
    pub roots: Vec<HierarchyNode>,
    pub rows: Vec<FlatHierarchyRow>,
    pub selected_index: usize,
    pub scroll_offset: usize,
    pub loading: bool,
    pub error: Option<String>,
    pending_expand_path: Option<Vec<usize>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HierarchyPopupLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub panel_bounds_px: [i32; 4],
    pub header_rect_px: [f32; 4],
    pub header_border_rect_px: [f32; 4],
    pub direction_tabs_px: [[f32; 4]; 2],
    pub active_tab_underline_rect_px: [f32; 4],
    pub list_rect_px: [f32; 4],
    pub list_bounds_px: [i32; 4],
    pub list_first_row_y_px: f32,
    pub row_height_px: f32,
    pub indent_step_px: f32,
    pub visible_rows: usize,
    pub selected_row_rect_px: Option<[f32; 4]>,
}

impl HierarchyPopupState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn title(&self) -> String {
        let base = match self.kind {
            HierarchyKind::Call => "Call Hierarchy",
            HierarchyKind::Type => "Type Hierarchy",
        };
        format!("{base} — {}", self.direction.label(self.kind))
    }

    pub fn open_loading(&mut self, kind: HierarchyKind, direction: HierarchyDirection) {
        self.visible = true;
        self.kind = kind;
        self.direction = direction;
        self.roots.clear();
        self.rows.clear();
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.loading = true;
        self.error = None;
        self.pending_expand_path = None;
    }

    pub fn open_with_roots(
        &mut self,
        kind: HierarchyKind,
        direction: HierarchyDirection,
        items: Vec<HierarchyItemInfo>,
    ) {
        self.visible = true;
        self.kind = kind;
        self.direction = direction;
        self.loading = false;
        self.error = None;
        self.pending_expand_path = None;
        self.roots = items.into_iter().map(HierarchyNode::from_info).collect();
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.rebuild_rows();
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.roots.clear();
        self.rows.clear();
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.loading = false;
        self.error = None;
        self.pending_expand_path = None;
    }

    pub fn set_error(&mut self, err: impl Into<String>) {
        self.loading = false;
        self.error = Some(err.into());
        self.pending_expand_path = None;
    }

    pub fn apply_children_response(&mut self, items: Vec<HierarchyItemInfo>) {
        self.loading = false;
        self.error = None;
        let Some(path) = self.pending_expand_path.take() else {
            // If no specific node was pending, attach to the first root if present.
            if let Some(root) = self.roots.first_mut() {
                root.children = items.into_iter().map(HierarchyNode::from_info).collect();
                root.children_loaded = true;
                root.expanded = true;
                self.rebuild_rows();
            }
            return;
        };
        if let Some(node) = node_at_path_mut(&mut self.roots, &path) {
            node.children = items.into_iter().map(HierarchyNode::from_info).collect();
            node.children_loaded = true;
            node.expanded = true;
        }
        self.rebuild_rows();
    }

    pub fn toggle_direction(&mut self) -> HierarchyAction {
        let next_dir = self.direction.flipped();
        self.set_direction(next_dir)
    }

    pub fn set_direction(&mut self, direction: HierarchyDirection) -> HierarchyAction {
        if self.direction == direction {
            return HierarchyAction::None;
        }
        self.direction = direction;
        self.error = None;
        self.pending_expand_path = None;
        let root_item = self.roots.first().map(|r| r.item.clone());
        if let Some(root) = self.roots.first_mut() {
            root.children.clear();
            root.children_loaded = false;
            root.expanded = false;
            self.pending_expand_path = Some(vec![0]);
            self.loading = true;
        } else {
            self.loading = false;
        }
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.rebuild_rows();
        HierarchyAction::SwitchDirection {
            root_item,
            direction,
        }
    }

    pub fn toggle_expand_selected(&mut self) -> HierarchyAction {
        let Some(row) = self.rows.get(self.selected_index).cloned() else {
            return HierarchyAction::None;
        };
        let Some(node) = node_at_path_mut(&mut self.roots, &row.node_path) else {
            return HierarchyAction::None;
        };
        if node.expanded {
            node.expanded = false;
            self.rebuild_rows();
            return HierarchyAction::Redraw;
        }
        if node.children_loaded {
            node.expanded = true;
            self.rebuild_rows();
            return HierarchyAction::Redraw;
        }
        let item = node.item.clone();
        self.pending_expand_path = Some(row.node_path);
        self.loading = true;
        self.error = None;
        HierarchyAction::RequestChildren {
            item,
            direction: self.direction,
        }
    }

    pub fn move_up(&mut self, max_visible_rows: usize) -> HierarchyAction {
        if self.rows.is_empty() {
            return HierarchyAction::None;
        }
        if self.selected_index > 0 {
            self.selected_index -= 1;
            self.ensure_selected_visible(max_visible_rows);
            HierarchyAction::Redraw
        } else {
            HierarchyAction::None
        }
    }

    pub fn move_down(&mut self, max_visible_rows: usize) -> HierarchyAction {
        if self.rows.is_empty() {
            return HierarchyAction::None;
        }
        if self.selected_index + 1 < self.rows.len() {
            self.selected_index += 1;
            self.ensure_selected_visible(max_visible_rows);
            HierarchyAction::Redraw
        } else {
            HierarchyAction::None
        }
    }

    pub fn select_visible_row(&mut self, visible_row: usize, max_visible_rows: usize) -> bool {
        let idx = self.scroll_offset + visible_row;
        if idx >= self.rows.len() {
            return false;
        }
        self.selected_index = idx;
        self.ensure_selected_visible(max_visible_rows);
        true
    }

    pub fn handle_enter(&mut self) -> HierarchyAction {
        let Some(row) = self.rows.get(self.selected_index) else {
            return HierarchyAction::None;
        };
        let target = row.item.target.clone();
        self.close();
        HierarchyAction::JumpTo(target)
    }

    pub fn handle_escape(&mut self) -> HierarchyAction {
        self.close();
        HierarchyAction::Closed
    }

    pub fn selected_row(&self) -> Option<&FlatHierarchyRow> {
        self.rows.get(self.selected_index)
    }

    pub fn visible_rows(&self, max_rows: usize) -> Vec<(usize, &FlatHierarchyRow)> {
        if self.rows.is_empty() || max_rows == 0 {
            return Vec::new();
        }
        let start = self.scroll_offset.min(self.rows.len() - 1);
        let end = (start + max_rows).min(self.rows.len());
        (start..end).map(|i| (i, &self.rows[i])).collect()
    }

    pub fn scroll_by(&mut self, delta: isize, max_rows: usize) {
        let max_start = self.rows.len().saturating_sub(max_rows.max(1)) as isize;
        self.scroll_offset = (self.scroll_offset as isize + delta).clamp(0, max_start) as usize;
    }

    fn ensure_selected_visible(&mut self, max_visible_rows: usize) {
        let rows = max_visible_rows.max(1);
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + rows {
            self.scroll_offset = self.selected_index + 1 - rows;
        }
        let max_start = self.rows.len().saturating_sub(rows);
        self.scroll_offset = self.scroll_offset.min(max_start);
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let mut path = Vec::new();
        for (idx, root) in self.roots.iter().enumerate() {
            path.push(idx);
            flatten_node(root, 0, &mut path, &mut self.rows);
            path.pop();
        }
        if self.rows.is_empty() {
            self.selected_index = 0;
            self.scroll_offset = 0;
        } else {
            self.selected_index = self.selected_index.min(self.rows.len() - 1);
            self.scroll_offset = self.scroll_offset.min(self.rows.len() - 1);
        }
    }

    pub fn layout(&self, viewport_rect_px: [f32; 4], scale_factor: f32) -> HierarchyPopupLayout {
        let scale = sanitize_scale(scale_factor);
        let [vx, vy, vw, vh] = viewport_rect_px;
        let vw = vw.max(0.0);
        let vh = vh.max(0.0);

        let margin_x = (12.0 * scale).round().min(vw * 0.08);
        let margin_y = (12.0 * scale).round().min(vh * 0.08);

        let max_w = (vw - 2.0 * margin_x).max(1.0);
        let max_h = (vh - 2.0 * margin_y).max(1.0);
        let panel_w = (HIERARCHY_MAX_W_LOGICAL * scale)
            .min(max_w)
            .max(1.0)
            .round();
        let panel_h = (HIERARCHY_MAX_H_LOGICAL * scale)
            .min(max_h)
            .max(1.0)
            .round();

        let panel_x = (vx + (vw - panel_w) * 0.5).round();
        let panel_y = (vy + (vh - panel_h) * 0.5).round();
        let panel_rect_px = [panel_x, panel_y, panel_w, panel_h];
        let border_rect_px = [panel_x - 1.0, panel_y - 1.0, panel_w + 2.0, panel_h + 2.0];

        let header_h = (HIERARCHY_HEADER_H_LOGICAL * scale)
            .round()
            .min(panel_h)
            .max(1.0);
        let header_rect_px = [panel_x, panel_y, panel_w, header_h];
        let header_border_h = if header_h >= 1.0 { 1.0 } else { 0.0 };
        let header_border_rect_px = [
            panel_x,
            panel_y + (header_h - header_border_h).max(0.0),
            panel_w,
            header_border_h,
        ];

        let pad_x = (HIERARCHY_PAD_X_LOGICAL * scale).round();
        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
        let tab0_label = HierarchyDirection::IncomingOrSupertypes.label(self.kind);
        let tab1_label = HierarchyDirection::OutgoingOrSubtypes.label(self.kind);
        let tab0_w = (tab0_label.len() as f32 * cell_w + 2.0 * pad_x)
            .min(panel_w * 0.45)
            .round();
        let tab1_w = (tab1_label.len() as f32 * cell_w + 2.0 * pad_x)
            .min((panel_w - tab0_w).max(0.0))
            .round();
        let tab1_x = panel_x + panel_w - tab1_w;
        let tab0_x = (tab1_x - tab0_w).max(panel_x);
        let direction_tabs_px = [
            [tab0_x, panel_y, tab0_w, header_h],
            [tab1_x, panel_y, tab1_w, header_h],
        ];
        let active_tab = match self.direction {
            HierarchyDirection::IncomingOrSupertypes => direction_tabs_px[0],
            HierarchyDirection::OutgoingOrSubtypes => direction_tabs_px[1],
        };
        let underline_h = (2.0 * scale).round().max(1.0).min(header_h);
        let active_tab_underline_rect_px = [
            active_tab[0],
            panel_y + (header_h - underline_h).max(0.0),
            active_tab[2],
            underline_h,
        ];

        let list_y = panel_y + header_h;
        let list_h = (panel_y + panel_h - list_y).max(0.0);
        let list_rect_px = [panel_x, list_y, panel_w, list_h];
        let pad_y = (HIERARCHY_PAD_Y_LOGICAL * scale).round();
        let list_first_row_y_px = list_y + pad_y;
        let row_height_px = (HIERARCHY_ROW_H_LOGICAL * scale).max(1.0);
        let visible_rows = ((list_h - pad_y).max(0.0) / row_height_px).floor() as usize;

        let selected_row_rect_px = if !self.rows.is_empty()
            && visible_rows > 0
            && self.selected_index >= self.scroll_offset
            && self.selected_index < self.scroll_offset + visible_rows
        {
            let rel = self.selected_index - self.scroll_offset;
            Some([
                panel_x,
                list_first_row_y_px + rel as f32 * row_height_px,
                panel_w,
                row_height_px,
            ])
        } else {
            None
        };

        HierarchyPopupLayout {
            border_rect_px,
            panel_rect_px,
            panel_bounds_px: [
                panel_x.round() as i32,
                panel_y.round() as i32,
                (panel_x + panel_w).round() as i32,
                (panel_y + panel_h).round() as i32,
            ],
            header_rect_px,
            header_border_rect_px,
            direction_tabs_px,
            active_tab_underline_rect_px,
            list_rect_px,
            list_bounds_px: [
                panel_x.round() as i32,
                list_y.round() as i32,
                (panel_x + panel_w).round() as i32,
                (list_y + list_h).round() as i32,
            ],
            list_first_row_y_px,
            row_height_px,
            indent_step_px: HIERARCHY_INDENT_LOGICAL * scale,
            visible_rows,
            selected_row_rect_px,
        }
    }

    pub fn hit_test(
        &self,
        layout: &HierarchyPopupLayout,
        x_px: f32,
        y_px: f32,
    ) -> Option<HierarchyHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if rect_contains(layout.direction_tabs_px[0], x_px, y_px) {
            return Some(HierarchyHitTarget::DirectionTab(
                HierarchyDirection::IncomingOrSupertypes,
            ));
        }
        if rect_contains(layout.direction_tabs_px[1], x_px, y_px) {
            return Some(HierarchyHitTarget::DirectionTab(
                HierarchyDirection::OutgoingOrSubtypes,
            ));
        }
        if rect_contains(layout.list_rect_px, x_px, y_px) && layout.visible_rows > 0 {
            let rel = y_px - layout.list_first_row_y_px;
            if rel >= 0.0 {
                let vis_row = (rel / layout.row_height_px).floor() as usize;
                if vis_row < layout.visible_rows && self.scroll_offset + vis_row < self.rows.len() {
                    return Some(HierarchyHitTarget::Row(vis_row));
                }
            }
        }
        None
    }
}

fn flatten_node(
    node: &HierarchyNode,
    depth: usize,
    path: &mut Vec<usize>,
    out: &mut Vec<FlatHierarchyRow>,
) {
    out.push(FlatHierarchyRow {
        node_path: path.clone(),
        depth,
        item: node.item.clone(),
        expanded: node.expanded,
        children_loaded: node.children_loaded,
        has_children: !node.children.is_empty() || !node.children_loaded,
    });
    if node.expanded {
        for (idx, child) in node.children.iter().enumerate() {
            path.push(idx);
            flatten_node(child, depth + 1, path, out);
            path.pop();
        }
    }
}

fn node_at_path_mut<'a>(
    roots: &'a mut [HierarchyNode],
    path: &[usize],
) -> Option<&'a mut HierarchyNode> {
    let (&first, rest) = path.split_first()?;
    let mut cur = roots.get_mut(first)?;
    for &idx in rest {
        cur = cur.children.get_mut(idx)?;
    }
    Some(cur)
}

fn rect_contains(rect: [f32; 4], x_px: f32, y_px: f32) -> bool {
    let [rx, ry, rw, rh] = rect;
    rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.1, 16.0)
    } else {
        1.0
    }
}
